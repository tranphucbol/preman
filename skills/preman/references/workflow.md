# Workflow

1. [Discover](#discover)
2. [Plan](#plan)
3. [Who owns which field](#who-owns-which-field)
4. [Write](#write)
5. [Verify](#verify)
6. [Close out](#close-out)

## Discover

Start with what exists:

```bash
preman list
preman lint
preman connections
preman protos
```

**HTTP.** Prefer an OpenAPI document when there is one, and check it against the code. Otherwise
follow each route: registration, middleware and auth, handler, request type and binding, validation,
response. Note path parameters, defaults and which fields are required. Health, metrics and debug
routes are left out unless asked for.

**gRPC.** Read the proto service, then its registration on the server, interceptors, the handler and
its validation. List every method with its stream kind. Say which are declared but not implemented.

**SQL, Kafka, Redis.** Take tables from migrations, topics and message types from the producer or
consumer code, and key patterns from the code that writes them.

Classify every operation as read-only, changes data, or unknown.

When the user has sample traffic or logs, use them to choose realistic example values and to see
which optional fields are really sent. Replace tokens, names, phone numbers, addresses, card and
account numbers, and real customer ids with made-up values of the same shape. A field seen in a log
but not in the contract is reported, not added.

## Plan

Show this and wait for a yes:

- the operations, each with its source `file:line` and its class
- what is left out, and why
- the tree of collections, folders and requests, with order
- each variable, why it is one, and whether it is shared or secret
- each script, and every host a script would call
- the exact files to create, change or delete
- conflicts between the sources, or between the source and what a person wrote

Structure:

- Separate collections when the auth or the way of running differs; folders inside one that share
  a base URL and auth.
- Name a folder after the service or resource, and put the longer name in its description.
- Give `order` in steps of 1000, so that a request can go between two others. Keep the order of an
  existing collection.
- Create one shared environment, `LOCAL`, unless asked for more.

## Who owns which field

| The source owns                                   | People own                          |
| ------------------------------------------------- | ----------------------------------- |
| method, path, `methodPath`, proto location        | names and descriptions              |
| query, header, metadata and body fields and types | example values                      |
| validation and required fields                    | disabled flags and order            |
| what kind of auth is needed                       | scripts and tests                   |
| topics, tables and commands the code uses         | environment and connection settings |

On an update:

- add a new field with an example value, and drop a removed one only when the plan said so;
- keep comments, key order and quoting: change the lines that need it, not the whole file;
- keep an existing `methodDescriptor` byte for byte, and leave it out of new requests;
- keep existing literals and variables as they are, unless the user asks to convert them;
- when an operation no longer exists, list its request as stale. Delete it only after a yes.

## Write

An empty repository needs no setup: the first `postman/collections/<Collection>/<Name>.request.yaml` makes it a
workspace. A folder is a directory. A collection or folder needs a
[`definition.yaml`](http.md#collection-and-folder) only for a description, auth, variables, scripts or its place in the
order. Copy the whole example file of the kind's page and change it: `$kind` is always there.

Each request description says what the call does, where its contract comes from, what auth and data
it needs, and whether it changes data. Leave real names and internal incidents out of it.

A request the user can paste as a command needs no writing by hand:

```bash
preman import --into Orders --dry-run -- curl -X POST http://localhost:8080/v1/orders -d '{"sku":"tea"}'
```

`--dry-run` prints the file. Look for a token or a `user:password@` in the paste before writing it: the
request's `url` keeps it.

## Verify

```bash
preman list                # every new request is there, under the right group
preman lint --strict       # nothing written is ignored, and nothing is known to fail
preman protos --check      # when gRPC changed: every declared proto compiles
preman env show -e LOCAL   # the variables the requests name exist
preman mock routes -e LOCAL   # when examples changed: each is a route, and none conflict
preman flow lint           # when a flow changed: every wire and request is there
```

`preman lint` does not say whether a `{{token}}` has a value: compare the tokens with the environment
and the collection's variables yourself. `preman env show` prints every value as it is, so run it only
for the shared environment, never for a personal one. When a warning is deliberate, for example
`grpc-schema-reflection`, say so in the report.

Lint does not read a gRPC message against its proto either. Compare each field name, type and enum
value with the proto by hand.

**Try an HTTP request against the [mock](mock.md#run-it)**, without the service: it needs one example. A flow of
HTTP requests can run the same way.

gRPC has no mock. To try its variables and pre-request scripts, point the request at a port nothing listens
on. As with the mock, this is safe only when no script of the request, its folders or its collection calls
`pm.sendRequest`:

```bash
preman run "Orders/gRPC/Watch Order" -e LOCAL --url localhost:1 --plaintext --timeout-request 1000 --no-save -v
```

The expected result is `UNAVAILABLE` and exit code `2`. It shows that every variable is
defined and the pre-request scripts run. An empty variable and a message with a wrong field give the
same result, so report neither the values nor the message as checked.

After the user approves a real call, run that one request with `--no-save` and report its
[exit code](running.md#exit-codes).

## Close out

Report the files written, the checks and their results, what was not verified, and stale requests
found. Say whether `postman/` is tracked by git, and search the diff for secrets before the user
commits it.
