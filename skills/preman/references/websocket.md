# WebSocket requests

One session: connect, send saved messages, read until something ends it, close. The file is Postman's, plus one key of
preman's own, `preman`, which says what an unattended run sends and when it stops.

**A collection run used to skip these requests. It now connects, takes up to 30 seconds for each by default, and can fail.**
Tell the user before you add one to a collection that runs in CI.

```yaml
# postman/collections/Orders/Order Updates.request.yaml
$kind: websocket-request
name: Order Updates
description: Status changes of one order, see internal/ws/orders.go:31. Subscribing changes no data.
url: "{{ws_url}}/v1/orders/updates"
headers:
  Sec-WebSocket-Protocol: orders.v1
messages: ./.resources/Order Updates.resources/messages
preman:
  send:
    - Subscribe
  stopAfter:
    maxMessages: 1
    idleMs: 5000
order: 5000
```

Each message is a file in the folder `messages` names:

```yaml
# postman/collections/Orders/.resources/Order Updates.resources/messages/Subscribe.message.yaml
$kind: websocket-message
name: Subscribe
contentType: json
content: |-
  {
    // one order only
    "subscribe": "orders",
    "order_id": "{{order_id}}"
  }
order: 1000
```

## Write

- **Only the messages in `send` go out**, by name, in that order, without waiting for answers. Without `send` the run only
  listens. Say in the plan which messages it sends and whether one changes data.
- `contentType` is required: `text`, `json`, `xml`, `html`, or `hex` and `base64` for bytes. Comments in `json` are not
  sent. Variables are filled in all of them.
- Offer protocols in the `Sec-WebSocket-Protocol` header. Leave out the handshake's other headers, such as `Upgrade` and
  `Sec-WebSocket-Key`: preman sets them.
- `ws://` or `wss://`. Path variables such as `:id` do not exist here; write `{{id}}`.
- **The collection's or folder's `auth` is inherited, so its token goes to this host.** When it must not, put the request in
  a folder whose `auth` is `type: noauth`.
- Keep a token in a header and not in the url: the url is printed and kept in the history.
- Postman may drop `auth` and `scripts` from the request's own file when it saves it (`websocket-postman-drops`). Put them on
  the folder, as `websocket:beforeRequest`, `websocket:onMessage` and `websocket:afterResponse`.

## From a wscat command

`preman import --into Orders -- wscat -c wss://host/live -s orders.v1 -x '{"subscribe":"orders"}'` writes the request and
one saved message for each `-x`, named `Message 1`, `Message 2`…, and lists them all in `send`. Rename them to what they do.
A login or token in the command lands in the file: move it to a variable.

## When it stops

At the first of `maxMessages` received (no default), `idleMs` of silence (2000), `maxDurationMs` (30000) or the server's
close. Set `maxMessages` when you know how many answers come: the run is then as fast as the server. Raise `idleMs` for a
server that takes longer than two seconds, or the run ends too early **and still exits `0`**, with a warning that nothing
came back. So assert on the messages.

## Scripts

- `onMessage` runs per message, with `pm.message.data` (read when it is a JSON object or array) and `pm.message.type`.
- `afterResponse` runs once at the end. `pm.response.json()` is the list of what was received, and `pm.response.close` is
  `{code, reason, endedBy}`.
- A script cannot send a message.

```text
pm.test("the subscription was confirmed", () => {
  pm.expect(pm.response.json()[0].type).to.equal("subscribed");
});
```

## Check and run

```bash
preman lint --strict
preman run "Orders/Order Updates" -e LOCAL --no-save
```

A run is a live call, and preman's mock server has no WebSocket. It exits `2` when it cannot connect, the connection is lost
without a close, or a message was not sent; `3` when the server refuses the handshake or closes with a code other than
1000 and 1001 (a close without a code is fine); `4` when a test failed.
