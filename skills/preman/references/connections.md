# Saved connections

SQL, Kafka and Redis requests name a saved connection. The workspace keeps all of them in one committed file:

```yaml
# .postman/connections.yaml
orders_db:
  url: "postgres://app:{{orders_db_password}}@localhost:5432/orders"
  label: Orders
orders_events:
  kind: kafka
  brokers:
    - localhost:9092
  label: Order events
order_cache:
  kind: redis
  url: redis://localhost:6379/0
  label: Order cache
```

| Kind  | Fields                                                                                                                                                                   |
| ----- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| SQL   | `url`, no `kind`. The scheme picks the database, see [sql.md](sql.md#databases)                                                                                          |
| Kafka | `kind: kafka`, `brokers`, `secureConnection` (TLS), `strictSSL` (check the certificate), `sasl` with `mechanism`, `username` and `password`, `schemaRegistry` with `url` |
| Redis | `kind: redis`, `url`: `redis://host:6379/0`, or `rediss://` for TLS                                                                                                      |

A Kafka cluster with TLS, a login and a schema registry:

```text
orders_events:
  kind: kafka
  brokers:
    - kafka.example.com:9093
  secureConnection: true
  sasl:
    mechanism: scram-sha-256
    username: orders_app
    password: "{{orders_events_password}}"
  schemaRegistry:
    url: https://registry.example.com
```

- **A password is a `{{variable}}`** with its value in a
  [personal environment](variables-and-secrets.md#where-a-secret-goes). The whole url or a broker may be one too, when
  it differs per environment.
- `sasl.mechanism` is `plain`, `scram-sha-256` or `scram-sha-512`.
- A Redis 5 server has no users: leave the name out, `redis://:{{cache_password}}@host:6379/0`.
- A private certificate authority or a client certificate is a [TLS option](running.md#tls), not a field here.
- Take host, port and database from the service's own settings, and name the connection after what it holds.

```bash
preman connections                       # list them; passwords are masked
preman connections show orders_db        # its variables, and the requests that use it
preman connections add session_cache --url redis://localhost:6379/1
preman connections test orders_db        # connects once: a live call, so ask first
```

`preman connections edit`, `preman connections rename` and `preman connections delete` change the file and keep the other
entries as they are. The last two list the requests that still use the old name; they do not change them.
