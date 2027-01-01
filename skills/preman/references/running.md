# Running requests

Everything here sends for real, except to a [mock](mock.md#run-it) you started or where it says otherwise. Ask first.

1. [One request](#one-request)
2. [A folder or a collection](#a-folder-or-a-collection)
3. [Rows of data](#rows-of-data)
4. [Reports](#reports)
5. [Exit codes](#exit-codes)
6. [TLS](#tls)
7. [Curl and grpcurl](#curl-and-grpcurl)
8. [Bringing a Postman workspace over](#bringing-a-postman-workspace-over)
9. [History](#history)

## One request

```bash
preman run "Orders/Get Order" -e LOCAL --no-save
```

- A request is named by its path in `preman list`, by a name only it has, or by its file. When several match, preman
  sends nothing, lists them and exits `1`: run it again with one line of that list. Without a selector it lists all.
- `-e` may be left out when there is one environment. `--var key=value` wins over it.
- `--url` replaces the target of an HTTP or gRPC request. **SQL, Kafka and Redis ignore it** and go to their connection.
- `-v` adds headers, bodies and script logs, `--json` prints the run as one object. Both show tokens.
- Control characters from a server or a script print as `\u001b`. In a pipe, a body keeps its own bytes.
- `--no-save` keeps what scripts set out of the environment file.
- `--timeout-request 5000` limits one call, ten minutes by default.

## A folder or a collection

Naming one runs all of it, by `order`, with shared variables and cookies: a script that sets `order_id` passes it on.
A run that stops at the first failure:

```bash
preman run Orders -e LOCAL --bail --no-save
```

Before running a group, list what is in it and which requests change data. Against a mock, run single requests or a
folder that holds HTTP only: `--url` does not turn away the others.

## Rows of data

`--iteration-data` runs a folder or collection once per row of a CSV file with a header, or of a JSON array of
objects. Each column is a variable, and an environment variable of the same name wins. `-n 3` sets the number of passes
instead.

```bash
preman run Signed -e LOCAL --iteration-data orders.csv --no-save
```

It does not apply to a single request: name its folder. Scripts read the row with `pm.iterationData.get("sku")`.

## Reports

```bash
preman run Orders -e LOCAL --reporter cli,junit --reporter-junit-export report.xml --no-save
```

Reporters are `cli`, `json` and `junit`. Only one may print; give the others a file, `--reporter-json-export` or
`--reporter-junit-export`. In CI, pass secrets with `--var` from the secret store and set `PREMAN_HISTORY=off`.

## Exit codes

| Code | Means                                                                                              |
| ---- | -------------------------------------------------------------------------------------------------- |
| `0`  | it worked, and every test passed                                                                   |
| `1`  | a file, a variable, a selector or a script is wrong; usually nothing was sent                      |
| `2`  | no answer: connection, TLS, timeout, a gRPC status other than `OK`, a Kafka read that kept nothing |
| `3`  | the server said no: HTTP outside 2xx, a gRPC `return_code`, a SQL or Redis error, a refused write  |
| `4`  | the call worked and a `pm.test` failed                                                             |

A group or a flow ends with the worst of its requests, in the order 1, 2, 3, 4.

## TLS

`https`, `grpcs`, `--tls` and `--plaintext` choose whether TLS is used. For a private certificate authority or a client
certificate, use `--ssl-extra-ca-certs`, `--ssl-client-cert` and `--ssl-client-key`, or keep them for the whole
workspace in `.postman/preman.yaml`, with paths relative to `.postman/`:

```text
tls:
  extraCaCerts: ca/internal-root.pem
  clientCert: ca/client.pem
  clientKey: ca/client.key
```

Do not commit a private key or a passphrase. `--insecure` turns the certificate check off: only when the user asks.

## Curl and grpcurl

`preman import` makes a request file from a command, see [workflow.md](workflow.md#write). The other way:

```bash
preman copy "Orders/Create Order" -e LOCAL --var api_version=v1
```

It sends nothing and prints the command **with every value in clear**, and lists which values it filled in. Scripts do
not run, so a signature they add is missing. A `{{name}}` left in a header or body has no value: a run fails on it unless a
script sets it. SQL, Kafka and Redis have no such command.

## Bringing a Postman workspace over

`preman migrate --list` and `preman migrate --workspace <name> --out <dir> --dry-run` copy a Postman cloud workspace to
files. They need the Postman app running and signed in, so leave them to the user.

## History

Every run is kept in preman's history on this machine, values in clear. Say who ran it and why with `PREMAN_AGENT` and
`PREMAN_PURPOSE`, and keep a run out with `PREMAN_HISTORY=off`:

```text
PREMAN_PURPOSE="check the new Get Order request" preman run "Orders/Get Order" -e LOCAL
```

The user reads it in the app. An agent reads it over [MCP](mcp.md); no command prints it.

## Test cases

When you test a change, send every case through preman, not a script of your own, and name it. The user then sees each
case in History with its result:

```text
PREMAN_CASE="amount as a string" PREMAN_EXPECT="code=-401" preman run "Orders/Create Order" -e LOCAL --var amount='"10"'
PREMAN_CASE="wrong signature" PREMAN_EXPECT='@status=200; code=-402' preman run "Orders/Create Order" -e LOCAL
```

- **Name**: at most 60 characters, a longer one is an error. Put what is different first and leave the endpoint out. The
  list shows about 28 characters. Use the same name when you send the case again.
- **`PREMAN_EXPECT`**: `field=value` from the JSON body (`data.items[0].id`) or `@status`. `;` between several, and all
  must match. `code=1` matches `1` and `"1"`; `code="1"` only the string. Write it before you send, from the
  requirement, never from the answer you got.
- A unary gRPC response leaves out a field that holds its default (`false`, `0`, the first enum value). Expect it all
  the same: `paid=false` passes. A misspelled field fails.
- preman compares, and only with the last request of the run. The result is in History alone: the output and the exit
  code stay the same. Read the response for your own report.
- When the evidence is a log line or a database row, leave `PREMAN_EXPECT` out. The case then says "Not checked".
- A flow takes `PREMAN_CASE` but not `PREMAN_EXPECT`.
