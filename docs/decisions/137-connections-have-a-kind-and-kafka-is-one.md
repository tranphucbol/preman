# 137: Connections have a kind, and Kafka is one

Status: Proposed

## Decision

`.postman/connections.yaml` holds connections of several kinds. An entry says which with `kind`; an
entry without one is a database, so every file written before this reads and saves as it did. Plan
041 has the phases.

```yaml
orders_db:
  url: "mysql://app:{{ordersPw}}@orders.db.test:3306/orders"
  label: Orders on QC
events:
  kind: kafka
  brokers:
    - broker-1.test:9093
    - "{{moreBrokers}}"
  secureConnection: true
  strictSSL: false
  sasl:
    mechanism: scram-sha-512
    username: app
    password: "{{eventsPw}}"
  schemaRegistry:
    url: https://registry.test
  label: Events on QC
```

- **A Kafka connection is what reaches the cluster.** Only `brokers` is required. A broker may be a
  variable that holds several with commas between. `secureConnection` (off when absent) and
  `strictSSL` (on when absent) are Postman's setting names with Postman's meaning. The schema
  registry is its url; one that needs a login has it in the url, which is masked when shown, as a
  request writes it today. Compression stays in the request's `settings`: it is how one producer
  writes, not how a cluster is reached. Certificates stay in the `--ssl-*` layers.
- **A `kafka-request` names its connection as `preman.connection`**, by name or through a variable.
  Postman's schema refuses a field it does not know, and `preman` is where record 124 already keeps
  preman's own keys.
- **A connection is used whole.** A request that names one takes brokers, login, TLS and registry
  from it and nothing from its folders' auth. Naming one and also holding its own `url`, `auth`,
  `secureConnection`, `strictSSL` or `schema.url` is an error that lists them, not a merge.
- **Lint reports both mistakes**: an unknown connection, or one of another kind, is
  `kafka-connection-unknown`, and a request with a connection and its own fields is
  `kafka-connection-mixed`.
- **A request without `preman.connection` runs as it did**, with the brokers, login and TLS it holds
  (record 124). Lint says nothing about it.
- **One model for every kind.** `preman-connection`, a crate that builds for wasm, holds
  `ConnectionSpec` with a variant per kind, and what differs between kinds: its texts, its
  password, its mask, its checks. The file, the engine calls and the page carry a
  `ConnectionSpec`. Reading, saving, renaming, duplicating, deleting, used by and moving a password
  are written once.
- **A write splices the values that changed** (record 134), brokers one by one. In a collection
  written on one line, `{…}` or `[…]`, that collection is written again when a key or an item is
  added or removed, and nothing around it.
- **Moving a request to a connection changes that request only.** Its brokers, login, TLS and registry
  become a connection, or it takes the saved one that already holds the same values.
- **A test asks the cluster and the registry separately.** It passes when the cluster answers; a
  registry that does not is reported beside it.
- **The CLI and MCP share one flat set of fields** (`ConnectionFields`) for adding and changing a
  connection of any kind. `preman connections` manages them from a terminal. Over MCP, listing,
  reading and testing are always offered, and every change needs the write switch of record 136.
- **A literal password is never shown**, by any front end: not in a login, not in a url's `password`
  parameter, and not in a url that does not parse.
- **An unknown kind is not an error until it is used.** It is listed and can be deleted. A known
  kind with a wrong shape still fails the file, as a database without a url does.

A new kind adds a variant and its struct in `preman-connection`, its schema in `preman-workspace`,
and where it points and how it is tested in `preman-api`; the compiler names the places.

## Rationale

A cluster reached by twenty requests had its brokers and its password in twenty files or in a
folder's auth, with its TLS switches in each request's settings. Databases had solved this already
with a named entry, an editor, a test and a masked password.

Alternatives considered:

- **A url for Kafka** (`kafka://user:password@a,b?…`) would have left the file's shape alone. There
  is no such url in use to paste, several brokers do not fit the codec of record 134, and the
  registry would be a second url inside the first.
- **Reading the kind from the url's scheme**, with no `kind` key, fails for a url that is one
  variable, and Kafka has no url.
- **A section per kind** (`databases:`, `kafka:`) would move every existing entry or give databases
  two places. **A file per kind** would need a rule for one name in two files. In one map a name is
  unique because it is a key.
- **The connection in the request's `url`** (`url: [events]`) is a field Postman knows, but there a
  name and a broker without a port look the same.
- **Letting the request override the connection** field by field needs a precedence rule across
  request, folder and connection, and a request could send a cluster's password to another broker.

## Consequences

- A preman older than this refuses the whole file once it holds a Kafka entry, databases included,
  because it asks every entry for a `url`. We accept that: people who share a workspace update
  together. Later kinds do not cost this again: an unknown kind is skipped from here on.
- Postman opens a request that names a connection, but sees no brokers and cannot run it. A request
  that must run in both keeps its own brokers.
- The engine calls for connections lost `Sql` from their names and carry a spec. The window and its
  engine are one binary, so nothing else speaks them.
- `kind` is absent from databases for good: writing it would change files nobody edited.
- `Move to personal environment` moves the login's password only. One written in the registry's url is
  masked, but moving it to a variable is done by hand.
- A rename or a delete does not touch the requests that name the connection. They are listed, and
  lint reports them until someone changes them.
- A label added to a database whose url line ends with a comment goes below that line; before, it
  went between the url and its comment.
- A connection test now uses the certificates of `.postman/preman.yaml`, for databases too, as a run
  always did.
- A connection belongs to no collection, so a test, the sidebar and the form read globals and the
  environment only. A run also reads its request's collection variables, so a connection can run and
  still fail its test with the variable named as not set.
- Two writers of the connections file, the window and a CLI say, take turns: each holds a lock on the
  workspace directory from its read to its write, or on Windows on a file in the user's temp
  directory, so nothing is left in the workspace. On a disk that cannot lock they do not wait for
  each other.
- A new Kafka request starts with an empty `preman.connection`, so it
  cannot be sent from Postman, and does not run until a connection is picked.
- Moving a request's own brokers to a connection writes two files: the connections file, then the
  request. When the request cannot be written, the added connection is taken out again, and the
  error says so if that fails too; a crash between the two leaves an unused connection. It is one
  request at a time. Twenty requests on the same brokers are moved one by one; after the first,
  the others are offered the connection it made.
- Picking a connection in the window drops the request's own brokers, login, TLS and registry as an
  unsaved edit, without asking.
