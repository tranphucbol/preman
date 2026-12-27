# Mock server and example responses

`preman mock` answers HTTP calls on this machine with the examples saved in the workspace, so a client, a test or
a [flow](flows.md) runs without the real service. It speaks HTTP/1.1 only: gRPC, SQL, Kafka and Redis have no mock.

1. [An example](#an-example)
2. [Run it](#run-it)
3. [Which example answers](#which-example-answers)
4. [Values from the call](#values-from-the-call)
5. [What was called](#what-was-called)
6. [A mock written as code](#a-mock-written-as-code)

## An example

An example lies in the `.resources` folder beside its request, under `<Request>.resources/examples/`:

```yaml
# postman/collections/Orders/.resources/Create Order.resources/examples/Created.example.yaml
$kind: http-example
name: Created
request:
  method: POST
  url: "{{http_url}}/{{api_version}}/orders"
response:
  statusCode: 201
  headers:
    content-type: application/json
  body:
    type: json
    content: |-
      { "id": "ord-{{$randomUUID}}", "sku": "{{$body 'sku'}}", "status": "created" }
order: 1000
```

```yaml
# postman/collections/Orders/.resources/Get Order.resources/examples/Found.example.yaml
$kind: http-example
name: Found
request:
  method: GET
  url: "{{http_url}}/{{api_version}}/orders/:order_id"
response:
  statusCode: 200
  headers:
    content-type: application/json
  body:
    type: json
    content: |-
      { "id": "{{order_id}}", "status": "created" }
order: 1000
```

- **Write a path parameter as `:order_id`.** An example's url is resolved from the environment, so
  `{{order_id}}` becomes the one path `/v1/orders/ord-1001` as soon as the environment gives it a value.
- `response.statusCode` is required. Take the statuses and body fields from the code or the spec, error answers
  too, one file each.
- A query parameter in the example's url or in its `queryParams` is one the call must have.
- `preman lint` does not read example files. `preman mock routes` does, and exits `1` on one it cannot read.
- `preman run "Orders/Get Order" --save-example "Found live"` keeps a real answer as an example. That is a live call.
  Take a new name: one the request already has is refused, and only after the call. The file holds what came back, so
  take tokens and personal data out of it.

## Run it

```bash
preman mock routes -e LOCAL                  # method, path and example of every route, then the conflicts
preman mock -e LOCAL --port 4010             # listens until it is stopped
```

The second command does not end by itself: start it in the background, wait for its line
`listening on http://127.0.0.1:4010`, and stop it when the work is done. Without `--port` it takes a free port and
names it in that line. Exit `2` means the port is taken. It reloads when an example, a request or an environment
changes. Leave `--host` alone: any other address opens the mock to the network.

Send a request to it by replacing the origin:

```bash
preman run "Orders/Create Order" -e LOCAL --url http://127.0.0.1:4010 --no-save
preman run "Orders/Get Order" -e LOCAL --url http://127.0.0.1:4010 --no-save
```

This proves the url, the variables, the scripts and the tests against the example, not that the service answers
that way. A script's `pm.sendRequest` still goes where its url says.

## Which example answers

The method and path decide, then the most specific route: a literal segment beats `:order_id`. Of one request's
examples on a route, the lowest `order` is the default. Two requests with an equally good example are a conflict,
answered `500` with both named. A call nothing matches gets `404` with the routes it nearly hit.

| A call sends                             | It gets                                             |
| ---------------------------------------- | --------------------------------------------------- |
| `x-mock-response-name: Found`            | the example of that name                            |
| `x-mock-response-code: 404`              | the first example with that status                  |
| `x-mock-match-request-body: true`        | the example whose saved request has the same body   |
| `x-mock-match-request-headers: X-Tenant` | the example whose saved request has the same header |
| `x-preman-mock-delay: 2000`              | the answer after two seconds                        |

`--unmatched 200` answers every other call too, which makes the mock a receiver for webhooks. `--delay 500` slows
every answer.

## Values from the call

A body or header value of an example may hold `{{order_id}}` (what `:order_id` matched), `{{$body 'items.0.sku'}}`,
`{{$queryParams 'page'}}`, `{{$headers 'x-tenant'}}`, `{{$pathSegments '1'}}` (counted from 0) and dynamic variables
such as `{{$randomUUID}}`. A second argument is the default: `{{$body 'note' 'none'}}`.

## What was called

```bash
preman mock calls --limit 20                 # newest calls of this workspace, kept in preman's history
```

`preman mock calls <id>` shows one whole, and `--as-command` prints it as curl. A test asks the running mock and
needs no sleep: `GET /__preman/calls?method=POST&path=/v1/orders&wait=5000` answers once such a call is there, and
`DELETE /__preman/calls` forgets them.

## A mock written as code

Use one only when an answer depends on what was sent before. It is Postman's format, a folder with a manifest and
a script:

```yaml
# postman/mocks/stock/config.yaml
name: Stock
port: 4020
scenarios:
  - name: default
    path: ./default.js
    default: true
  - name: broken
    path: ./default.js
    conditions:
      error:
        status_code: 503
```

```js
// postman/mocks/stock/default.js
const http = require("http");

const server = http.createServer(async (req, res) => {
  // @endpoint POST /v1/reservations
  if (req.method === "POST" && req.url === "/v1/reservations") {
    const held = await pm.state.increment("held", req.body.quantity);
    res.writeHead(201, { "content-type": "application/json" });
    res.end(JSON.stringify({ sku: req.body.sku, held }));
    return;
  }
  res.writeHead(404, { "content-type": "application/json" });
  res.end(JSON.stringify({ error: "not found" }));
});

server.listen(process.env.PORT);
```

```bash
preman mock list                             # the code mocks, and why one cannot run
preman mock endpoints stock                  # its // @endpoint comments
preman mock stock                            # listens on the manifest's port until it is stopped
preman mock state stock                      # what pm.state holds; `clear` empties it
```

- `req.body` is the parsed body. `pm.state` has `get`, `set`, `delete`, `increment`, `push` and more; each returns
  a promise. It outlives the mock, so clear it before a test that counts.
- A call picks a scenario with `x-mock-scenario: broken`, a run with `--scenario`. Conditions are `error`,
  `latency`, `rate_limit` and `chaos`.
- `require` knows `http`, `url`, `crypto` and other basics, and the libraries of a
  [request script](scripts.md). A script that needs more, a file or the network, does not start here, and
  `preman lint` warns `mock-needs-node`.
