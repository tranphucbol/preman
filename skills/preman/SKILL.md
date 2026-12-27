---
name: preman
description: Write, check and run preman workspaces, which keep API requests as Postman YAML files under postman/ in a repository. Covers HTTP, gRPC, SQL (MySQL, MariaDB, TiDB, Postgres, SQLite), Kafka, Redis and WebSocket requests, saved connections, test and signing scripts, flows that chain requests, and a local mock server. Use when asked to create, add or sync requests for an API, service, proto, topic, table or cache; to chain requests into a .flow; to mock an API or write example responses; to write or fix a .request.yaml, .example.yaml, definition.yaml, environment or .postman/connections.yaml file; to run or check requests with the preman command; or to turn a curl or grpcurl command into a request or back. Reads the contract from the source, shows a plan before it writes, and sends nothing without approval.
license: GPL-3.0-or-later
---

# preman

preman runs requests that live as files: Postman's Local View YAML under `postman/`, with
preman's own settings under `.postman/`. Write those files from what the repository says about
its API, and check them with the `preman` command.

## Read only what the work needs

To write or change any file, read [workflow.md](references/workflow.md) first: the plan, who owns
which field, and how to verify. Then read the row of the work.

| Work                           | File                   | Read                                                            | Check, sending nothing  |
| ------------------------------ | ---------------------- | --------------------------------------------------------------- | ----------------------- |
| HTTP, GraphQL, event streams   | `<Name>.request.yaml`  | [http.md](references/http.md)                                   | `preman lint --strict`  |
| gRPC, unary and streaming      | `<Name>.request.yaml`  | [grpc.md](references/grpc.md)                                   | `preman protos --check` |
| MySQL, TiDB, Postgres, SQLite  | `<Name>.request.yaml`  | [sql.md](references/sql.md)                                     | `preman lint --strict`  |
| Kafka, publish and read        | `<Name>.request.yaml`  | [kafka.md](references/kafka.md)                                 | `preman lint --strict`  |
| Redis                          | `<Name>.request.yaml`  | [redis.md](references/redis.md)                                 | `preman lint --strict`  |
| WebSocket                      | `<Name>.request.yaml`  | [websocket.md](references/websocket.md)                         | `preman lint --strict`  |
| Saved connections              | `connections.yaml`     | [connections.md](references/connections.md)                     | `preman connections`    |
| A `{{variable}}` or a secret   | `*.environment.yaml`   | [variables-and-secrets.md](references/variables-and-secrets.md) | compare names by hand   |
| Tests and pre-request scripts  | inside the request     | [scripts.md](references/scripts.md)                             | `preman lint --strict`  |
| Requests chained in a flow     | `postman/flows/*.flow` | [flows.md](references/flows.md)                                 | `preman flow lint`      |
| Mock server, example responses | `<Name>.example.yaml`  | [mock.md](references/mock.md)                                   | `preman mock routes`    |
| Run, data rows, reports, curl  | none                   | [running.md](references/running.md)                             | `preman list`           |
| preman's MCP tools are offered | drafts in the app      | [mcp.md](references/mcp.md)                                     | `lint_flow`, `read_tab` |

`preman schema <type>` has every field of a YAML file: `http`, `grpc`, `kafka`, `websocket`, `collection`
and more; for a flow's blocks, `preman flow kinds --json`. Look there before you write a field no example here has. `preman --help`, and `--help` after `flow`, `mock`,
`connections` or `schema`, describe the installed version. When one disagrees with this skill, the command is right.

## What a command does to the world

| Command                                                                                 | Effect                                                                 |
| --------------------------------------------------------------------------------------- | ---------------------------------------------------------------------- |
| `preman list`, `lint`, `schema`, `protos`, `protos --check`, `flow lint`, `mock routes` | Reads files. Run it whenever it helps                                  |
| `preman run`, `preman flow run`, `preman connections test`                              | A live call, unless all of it goes to your own mock. Ask first         |
| `CREATE`, `ALTER`, `DROP`, `RENAME`, `TRUNCATE` on MySQL, MariaDB or TiDB               | Final at once. Refused without `--commit`, and in a flow always        |
| `preman mock`                                                                           | Listens on this machine until stopped. Run it in the background        |
| `preman env show`, `preman copy`                                                        | Prints values as they are, secrets too. Not for a personal environment |
| `preman import`, `preman env set`, `preman protos link`, `preman protos unlink`         | Changes files or links. Part of the plan                               |
| `preman connections add`, `edit`, `rename`, `delete`                                    | Changes the connections file. Part of the plan                         |

A flow is written as a file by hand: no command creates one. The canvas, and MCP, need the desktop
app open. SQL, Kafka, Redis and WebSocket have no mock: without a server, only check their files.

## Rules

1. **Look first, then ask.** Read `postman/collections/` to tell a create from an update. Show the
   plan (what, where from, file tree, variables, scripts) and wait for a yes before writing.
2. **Every field has a source.** Take paths, fields and types from an OpenAPI document, a proto or
   the code, and cite `file:line` in the plan. Traffic and logs give example values, never the
   contract.
3. **Keep what people wrote.** Sync the fields the source owns. Leave descriptions, examples,
   disabled flags, order, scripts and environment values alone; report a conflict and ask.
4. **No secrets or personal data in committed files.** Write a `{{variable}}` and keep its value
   where [variables-and-secrets.md](references/variables-and-secrets.md) says. Do not repeat a secret
   in chat, plans or commands.
5. **Never send without approval.** Say of each request whether it changes data, or that this is
   unknown. `mutationsEnabled` and `--commit` each need their own yes, and
   [no rollback undoes a `DROP` and its like](references/sql.md#reading-and-writing). A request sent to a
   mock you started is no live call, unless a script calls `pm.sendRequest`.
6. **Write the files directly.** No generator, no classic collection JSON, no Postman cloud mapping.
7. **Few variables.** A value is a literal unless it changes per environment, is secret, is set by a
   script, or is shared by several requests.
8. **Assert only what the source proves.** HTTP 200 can carry a business failure.
9. **Verify, then stop.** Run the row's check, report what ran and what did not, and leave the
   commit to the user.

## Where files go

```text
.postman/resources.yaml                               the .proto files requests use
.postman/connections.yaml                             saved databases, Kafka and Redis servers
.postman/preman.yaml                                  preman's own settings; only when one is needed
postman/environments/LOCAL.environment.yaml           shared values, committed
postman/collections/<Collection>/.resources/definition.yaml
postman/collections/<Collection>/<Folder>/<Name>.request.yaml
postman/collections/<Collection>/<Folder>/.resources/<Name>.resources/examples/<Example>.example.yaml
postman/flows/<Name>.flow
postman/mocks/<mock>/config.yaml                      a mock written in JavaScript, beside default.js
```

preman finds the workspace by walking up from the current directory; `-d <path>` names another one.
