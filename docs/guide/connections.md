# Saved connections

A workspace keeps its databases, Kafka clusters and Redis servers in `.postman/connections.yaml`, and a request
names the one it runs on.
[Decision 137](../decisions/137-connections-have-a-kind-and-kafka-is-one.md) explains why it is
built this way.

```yaml
orders_db:
  url: "mysql://app:{{ordersPw}}@localhost:3306/orders"
  label: Orders
orders_events:
  kind: kafka
  brokers:
    - localhost:9092
    - "{{moreBrokers}}"
  secureConnection: true
  sasl:
    mechanism: scram-sha-512
    username: app
    password: "{{ordersEventsPw}}"
  schemaRegistry:
    url: http://localhost:8081
  label: Order events
order_cache:
  kind: redis
  url: "rediss://app:{{cachePw}}@localhost:6380/0"
  label: Order cache
```

An entry without a `kind` is a database: see [Querying a database](sql.md) for its url. The file is
committed with the workspace, so write a password as a `{{variable}}` and keep its value in a
[personal environment](../reference.md#personal-environments).

## Kafka

| Key                | Meaning                                                                                       |
| ------------------ | --------------------------------------------------------------------------------------------- |
| `brokers`          | Required. Each is `host:port`, or a variable that may hold several with commas between        |
| `secureConnection` | Whether to use TLS. Off when absent                                                           |
| `strictSSL`        | Whether to check the server's certificate. On when absent                                     |
| `sasl`             | `mechanism` (`plain`, `scram-sha-256` or `scram-sha-512`), `username` and `password`          |
| `schemaRegistry`   | `url` of the registry that Avro messages use. A registry that needs a login has it in the url |
| `label`            | A name to read                                                                                |

A private certificate authority or a client certificate comes from the `--ssl-*` options and
`.postman/preman.yaml`, as for every other request.

A `kafka-request` names its connection under the `preman` key, by name or through a variable:

```yaml
preman:
  connection: orders_events
```

The connection is used whole. The request takes its brokers, login, TLS and schema registry from it,
and nothing from the authentication of its collection or folders. A request that names a connection
and also sets its own `url`, `auth`, `settings.secureConnection`, `settings.strictSSL` or
`schema.url` is refused with a list of those fields. `settings.compression` stays in the request.

A request that names no connection runs on the brokers it holds itself, in Postman's layout. Postman
cannot send a request that names a connection, so one that must run in both keeps its own brokers.

## Redis

| Key     | Meaning                                                                                               |
| ------- | ----------------------------------------------------------------------------------------------------- |
| `url`   | Required. `redis://user:password@host:port/database`. `rediss://` uses TLS and checks the certificate |
| `label` | A name to read                                                                                        |

The server must be Redis 5.0 or later. The port is `6379` and the database `0` when absent. A server
with only a password takes `redis://:{{cachePw}}@localhost`; Redis 5 has no users, so it always does.
For a [Redis Cluster](redis.md#on-a-redis-cluster), name any one node: a request follows the key to the
node that holds it, and the connection test checks the named node only. Sentinel is not asked for the
primary.

In the app, a Redis connection's form shows the url as a host, port, user, password, database number
and TLS, which is off or verified. Pasting a `redis://` url into a new connection picks the type.

A `redis-request` names its connection in its `connection` key and holds one command:

```yaml
$kind: redis-request
name: Order Fields
connection: order_cache
command: HGETALL order:{{orderId}}
```

See [Sending a Redis command](redis.md) for what it may send and how the reply reads.

## In the window

The sidebar's **Connections** section lists every connection in the order of the file, each with
its product's mark. `+` makes one: pick a database, Kafka or Redis, then fill the form. **Test** works on
what the form holds, before you save. A password written out in the file gets a warning and
**Move to personal environment**, which leaves a variable in its place. A login written in the
registry's url is masked but has to be moved by hand.

A new Kafka request starts with an empty connection field: pick a saved one or make a new one. A
request that holds its own brokers can be moved to a connection, one request at a time
([A Kafka request](desktop.md#a-kafka-request)).

## From the command line

```sh
preman connections
preman connections add orders_events --brokers localhost:9092 --tls verify \
  --sasl scram-sha-512 --username app --password '{{ordersEventsPw}}'
preman connections test orders_events
preman connections add order_cache --url 'rediss://app:{{cachePw}}@localhost:6380/0'
preman connections edit orders_events --label "Order events"
```

`show`, `rename`, `duplicate` and `delete` take a name too, and `--json` works with all of them.
`edit` changes the fields you give and leaves the rest of the file as it was. `rename` and `delete`
do not change requests: they list the ones that still name the old connection. Every option is in
the [reference](../reference.md#connections).

Passwords are always shown masked.

## Testing one

`preman connections test` connects once and closes the connection. For Kafka it says which broker
answered, how many brokers the cluster has, how many topics the login can see, and the TLS version.
A test reads its variables from the globals and the environment. A run reads the collection's too, so
a connection whose variable is set on a collection runs, but its test says the variable is not set.

The schema registry is asked separately: when it does not answer, its line says so and the test still
passes, because the cluster is reachable. For a database or a Redis server it says the server's
version and the TLS facts.

A test that cannot connect exits `2` with the server's own words, and names the variable the refused
password came from.

## For agents

Agents list, read and test connections over [MCP](mcp.md), and change them only when you allow it.
