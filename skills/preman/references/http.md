# HTTP requests

1. [Collection and folder](#collection-and-folder)
2. [A read](#a-read)
3. [A JSON body](#a-json-body)
4. [Other bodies](#other-bodies)

## Collection and folder

Both use the same file. `variables` counts in a collection only.

```yaml
# postman/collections/Orders/.resources/definition.yaml
$kind: collection
name: Orders
description: The order service, over HTTP and gRPC.
order: 1000
variables:
  - key: api_version
    value: v1
auth:
  type: bearer
  credentials:
    token: "{{access_token}}"
```

Requests inherit `auth`. The types are `noauth`, `bearer` (`token`), `basic` (`username`,
`password`) and `apikey` (`key`, `value`, `in: header` or `query`). Any other type is an error. For auth
sent in plain headers, use `noauth` and write the headers.

## A read

```yaml
# postman/collections/Orders/Get Order.request.yaml
$kind: http-request
name: Get Order
description: |-
  `GET /v1/orders/{id}` reads one order. Handler: `internal/http/order.go:42`.
  Read-only. Needs a bearer token.
url: "{{http_url}}/{{api_version}}/orders/{{order_id}}"
method: GET
headers:
  Accept: application/json
queryParams:
  - key: expand
    value: items
  - key: include_deleted
    value: "false"
    disabled: true
scripts:
  - type: afterResponse
    language: text/javascript
    code: |-
      pm.test("it is the order that was asked for", () => {
        pm.expect(pm.response.json().id).to.equal(pm.variables.get("order_id"));
      });
order: 1000
```

- Quote a `url` that starts with `{{`: YAML reads a bare `{` as a map.
- A query parameter goes in `queryParams` or in the url, not both.

## A JSON body

`content` is text, never a YAML object. `raw`, `text`, `xml`, `html` and `javascript` work the same way.

```yaml
# postman/collections/Orders/Create Order.request.yaml
$kind: http-request
name: Create Order
description: |-
  `POST /v1/orders` creates an order. Handler: `internal/http/order.go:87`.
  Changes data. The id it returns becomes `order_id` for the requests after it.
url: "{{http_url}}/{{api_version}}/orders"
method: POST
headers:
  Content-Type: application/json
body:
  type: json
  content: |-
    {
      "sku": "tea-250g",
      "quantity": 2,
      "note": "leave at the door"
    }
scripts:
  - type: afterResponse
    language: text/javascript
    code: |-
      const order = pm.response.json();
      pm.test("the order has an id", () => {
        pm.expect(order.id).to.be.a("string");
      });
      if (order.id) pm.environment.set("order_id", order.id);
order: 2000
```

A comment in a `json` body is sent with it, and lint warns.

## Other bodies

Members of a urlencoded form have no `type`; Postman refuses one. Members of a multipart form have
one.

```yaml
# postman/collections/Orders/Quote.request.yaml
$kind: http-request
name: Quote
url: "{{http_url}}/quote"
method: POST
auth:
  type: noauth
body:
  type: urlencoded
  content:
    - key: sku
      value: tea-250g
    - key: coupon
      value: SPRING
      disabled: true
order: 3000
```

```yaml
# postman/collections/Orders/Attach Receipt.request.yaml
$kind: http-request
name: Attach Receipt
url: "{{http_url}}/{{api_version}}/orders/{{order_id}}/receipt"
method: POST
body:
  type: formdata
  content:
    - type: text
      key: description
      value: Receipt for the order
    - type: file
      key: receipt
      src: ./fixtures/receipt.txt
order: 4000
```

`src` is read from the workspace root, and a path outside it is refused. A body that is one file is
`type: file` with `file.src`. Keep the wire format the handler reads; do not turn multipart into
urlencoded to make a run pass.

```yaml
# postman/collections/Orders/Order Graph.request.yaml
$kind: http-request
name: Order Graph
url: "{{http_url}}/graphql"
method: POST
body:
  type: graphql
  graphql:
    query: |-
      query Order($id: ID!) {
        order(id: $id) { id status }
      }
    variables: |-
      { "id": "{{order_id}}" }
order: 5000
```

A server-sent event stream is an ordinary `GET` with `Accept: text/event-stream`. The command line waits
for it to end, so give it a `--timeout-request`.
