# gRPC requests

One request per method, of any kind: unary, server-streaming, client-streaming and bidirectional.
The kind comes from the proto; the request file looks the same.

1. [Declare the proto](#declare-the-proto)
2. [Unary](#unary)
3. [Streams](#streams)
4. [Without a proto](#without-a-proto)
5. [Folder](#folder)
6. [Refused calls](#refused-calls)

The examples on this page use this proto:

```proto
// api/orders/v1/orders.proto
syntax = "proto3";

package orders.v1;

import "google/protobuf/timestamp.proto";
import "google/protobuf/wrappers.proto";

service OrderService {
  rpc CreateOrder(CreateOrderRequest) returns (Order);
  rpc WatchOrder(WatchOrderRequest) returns (stream Order);
  rpc ImportOrders(stream CreateOrderRequest) returns (ImportSummary);
}

enum Channel {
  CHANNEL_UNSPECIFIED = 0;
  CHANNEL_WEB = 1;
}

message CreateOrderRequest {
  string sku = 1;
  int32 quantity = 2;
  int64 amount_minor = 3;
  Channel channel = 4;
  google.protobuf.Timestamp deliver_after = 5;
  google.protobuf.StringValue note = 6;
  oneof payer {
    string account_id = 7;
    string voucher_code = 8;
  }
}

message WatchOrderRequest { string order_id = 1; }
message Order { string id = 1; string status = 2; }
message ImportSummary { int32 imported = 1; }
```

## Declare the proto

```yaml
# .postman/resources.yaml
localResources:
  specs:
    - ../api/orders/v1/orders.proto
```

The path is relative to `.postman/`. Declaring a proto offers its methods in the app's picker and
makes its folders import roots. Without it, an `import` of a sibling file may not be found. When this file
exists, add to `specs` and leave its other keys alone.

An import that lives under a root no declared proto sits in, such as `third_party/`, needs
`protos.includeDirs` in `.postman/preman.yaml`:

```yaml
# .postman/preman.yaml
protos:
  includeDirs:
    - ../third_party/proto
```

**A proto from another repository** is not copied. It is named through a shared link, the same path on
every machine, `/Users/Shared/postman-protos/<repository>/<path in it>`, both in `specs` and in the
request. Each machine points the link at its own checkout once:

```bash
preman protos                                  # what is declared, and which links are missing
preman protos link billing-api ~/repos/billing-api
preman protos --check                          # compile every declared proto and list its methods
```

`--repoint` moves a link that points elsewhere. When a workspace names its own protos through a link,
`preman protos unlink` makes them relative again.

## Unary

```yaml
# postman/collections/Orders/gRPC/Create Order.request.yaml
$kind: grpc-request
name: Create Order
description: |-
  orders.v1.OrderService.CreateOrder. Handler: `internal/grpc/orders.go:31`. Changes data.
url: "{{grpc_url}}"
methodPath: orders.v1.OrderService.CreateOrder
schema:
  source: file
  location: ../../../../api/orders/v1/orders.proto
message:
  content: |-
    {
      "sku": "tea-250g",
      "quantity": 2,
      "amount_minor": "150000",
      "channel": "CHANNEL_WEB",
      "deliver_after": { "seconds": "1767225600", "nanos": 0 },
      "note": { "value": "leave at the door" },
      "account_id": "acc-1"
    }
metadata:
  - key: x-request-id
    value: "{{$guid}}"
settings: {}
scripts:
  - type: afterResponse
    language: text/javascript
    code: |-
      const message = pm.response.messages.idx(0).data;
      const order = typeof message === "string" ? JSON.parse(message) : message;
      pm.test("the order has an id", () => {
        pm.expect(order.id).to.be.a("string");
      });
order: 1000
```

- `methodPath` is `package.Service.Method`, with dots.
- `schema.location` is relative to the request file. Name the proto that defines the service.
- Write `metadata` as a list, with lowercase keys, which is Postman's form. preman reads a map too. Inherited `auth` becomes metadata, so do
  not also write `authorization`.
- Leave `methodDescriptor` out of a new request, and unchanged in an old one. It is Postman's
  snapshot of the schema, used only when the proto cannot be loaded.

| Proto type                         | In the message                                                   |
| ---------------------------------- | ---------------------------------------------------------------- |
| 32-bit integers, `float`, `double` | number                                                           |
| 64-bit integers                    | string, so that no digit is lost                                 |
| `bytes`                            | base64 string                                                    |
| enum                               | the value's name                                                 |
| `repeated`, `map`                  | array, object                                                    |
| `Timestamp`, wrappers              | their fields: `{ "seconds": "…", "nanos": 0 }`, `{ "value": … }` |
| `oneof`                            | one of its fields                                                |

Use the proto's own field names. Quote a `{{variable}}` in a string or 64-bit field. Leave out optional
fields nothing shows to be used, and keep a zero that means something.

## Streams

A server stream takes one message. `onMessage` runs for each message received; `afterResponse` runs
once at the end and sees them all:

```yaml
# postman/collections/Orders/gRPC/Watch Order.request.yaml
$kind: grpc-request
name: Watch Order
description: orders.v1.OrderService.WatchOrder, a server stream. Read-only. Ends when the order closes.
url: "{{grpc_url}}"
methodPath: orders.v1.OrderService.WatchOrder
schema:
  source: file
  location: ../../../../api/orders/v1/orders.proto
message:
  content: |-
    { "order_id": "{{order_id}}" }
scripts:
  - type: onMessage
    language: text/javascript
    code: |-
      console.log(JSON.stringify(pm.message));
  - type: afterResponse
    language: text/javascript
    code: |-
      pm.test("at least one status came", () => {
        pm.expect(pm.response.messages.count()).to.be.above(0);
      });
order: 2000
```

A client or bidirectional stream takes a JSON array. Its messages are sent in order, then the
request ends its side:

```yaml
# postman/collections/Orders/gRPC/Import Orders.request.yaml
$kind: grpc-request
name: Import Orders
description: orders.v1.OrderService.ImportOrders, a client stream. Changes data.
url: "{{grpc_url}}"
methodPath: orders.v1.OrderService.ImportOrders
schema:
  source: file
  location: ../../../../api/orders/v1/orders.proto
message:
  content: |-
    [
      { "sku": "tea-250g", "quantity": 1 },
      { "sku": "cup-white", "quantity": 4 }
    ]
order: 3000
```

An array on a unary or server-streaming method is an error. `--timeout-request` covers the whole
stream, so give one to a stream the server does not end. Postman may not show the array as preman
sends it; say so when the collection is also used there.

## Without a proto

When the server has reflection on and the proto cannot be had, `schema: { source: reflection }`
asks the server at each run. Lint warns `grpc-schema-reflection`, because it cannot check the method.
Prefer the proto; for one try, `preman run "Orders/gRPC/Watch Order" --reflect` writes nothing.

## Folder

The folder these requests are in has its own definition. Scripts at this level carry a prefix; see
[scripts.md](scripts.md).

```yaml
# postman/collections/Orders/gRPC/.resources/definition.yaml
$kind: collection
name: gRPC
description: orders.v1.OrderService, defined in api/orders/v1/orders.proto.
order: 6000
```

## Refused calls

A status other than `OK` exits `2` and skips `afterResponse`, so a test there never sees `NOT_FOUND`.
Write an expected refusal in the description instead. A stream that fails halfway has already run
`onMessage` for each message that came before.
