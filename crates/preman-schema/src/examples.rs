//! One small whole file for each type.

pub const HTTP: &str = r#"$kind: http-request
url: "{{base_url}}/orders"
method: POST
body:
  type: json
  content: '{"item": "book"}'
"#;

pub const GRPC: &str = r#"$kind: grpc-request
name: Get order
url: "{{grpc_host}}"
methodPath: shop.v1.OrderService/GetOrder
message:
  content: '{"id": "42"}'
schema:
  location: ../../../protos/shop/v1/orders.proto
"#;

pub const KAFKA: &str = r#"$kind: kafka-request
name: Order created
mode: producer
messages:
  - topic: orders
    key:
      content: "42"
    value:
      contentType: json
      content: '{"id": "42"}'
preman:
  connection: events
"#;

pub const SQL: &str = r#"$kind: sql-request
name: Find order
connection: shop
query: SELECT * FROM orders WHERE id = {{order_id}}
"#;

pub const REDIS: &str = r#"$kind: redis-request
name: Read session
connection: cache
command: GET session:{{session_id}}
"#;

pub const WEBSOCKET: &str = r#"$kind: websocket-request
name: Order updates
url: "{{ws_url}}/orders"
messages: ./.resources/Order updates.resources/messages
preman:
  send: [Subscribe]
  stopAfter:
    maxMessages: 1
"#;

pub const WEBSOCKET_MESSAGE: &str = r#"$kind: websocket-message
name: Subscribe
contentType: json
content: '{"subscribe": "orders"}'
"#;

pub const COLLECTION: &str = r#"$kind: collection
name: Orders
auth:
  type: bearer
  credentials:
    token: "{{token}}"
variables:
  - key: base_url
    value: https://api.example.com
"#;

pub const EXAMPLE: &str = r#"$kind: http-example
name: Created
request:
  method: POST
  url: "{{base_url}}/orders"
response:
  statusCode: 201
  headers:
    Content-Type: application/json
  body:
    type: json
    content: '{"id": "42"}'
"#;

pub const ENVIRONMENT: &str = r#"name: Local
values:
  - key: base_url
    value: http://localhost:8080
"#;

pub const MOCK: &str = r#"name: Orders
port: 4510
scenarios:
  - name: default
    path: ./default.js
    default: true
  - name: slow
    path: ./default.js
    conditions:
      latency:
        delay_ms: 2000
"#;

pub const RESOURCES: &str = r#"localResources:
  specs:
    - ../protos/shop/v1/orders.proto
"#;

pub const CONNECTIONS: &str = r#"shop:
  url: postgres://app:{{db_password}}@localhost:5432/shop
events:
  kind: kafka
  brokers:
    - localhost:9092
cache:
  kind: redis
  url: redis://localhost:6379/0
"#;

pub const PREMAN: &str = r#"tls:
  extraCaCerts: ../certs/ca.pem
protos:
  includeDirs:
    - ../protos
"#;
