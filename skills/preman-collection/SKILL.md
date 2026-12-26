---
name: preman-collection
description: Create or update preman requests, which are Postman collections kept as YAML files under postman/ in a repository, for HTTP, gRPC (unary and streaming), SQL, Kafka and Redis. Use when asked to create, add or sync requests for an API, service, proto, topic, table or cache; to write or fix a .request.yaml, definition.yaml, environment or .postman/connections.yaml file; to add tests or signing scripts to a request; or to check requests with preman list, preman lint or preman protos. Reads the contract from specs, protos and source, proposes a plan, writes the files after confirmation and verifies them, keeping what people wrote by hand.
license: GPL-3.0-or-later
---

# preman collection

preman runs requests that live as files: Postman's Local View YAML under `postman/`, with
preman's own settings under `.postman/`. This skill writes and updates those files from what the
repository says about its API. It creates and updates; it does not restore deleted folders.

## Read what the work needs

- Always: [references/workflow.md](references/workflow.md), for discovery, the plan, who owns which
  field, and verification; and [references/variables-and-secrets.md](references/variables-and-secrets.md).
- HTTP: [references/http.md](references/http.md)
- gRPC: [references/grpc.md](references/grpc.md)
- SQL, Kafka, Redis and saved connections: [references/connections.md](references/connections.md)
- Any pre-request script or test: [references/scripts.md](references/scripts.md)

`preman --help` lists every command of the version installed here. When it and this skill disagree,
the command is right.

## Rules

1. **Look first, then ask.** Read `postman/collections/` to tell a create from an update, and ask
   only when it stays unclear. Present the plan (endpoints, exclusions, file tree, variables,
   scripts, exact file operations) and wait for a yes before writing or deleting anything.
2. **Every field has a source.** Take each path, field and type from an OpenAPI document, a proto or
   the code, and cite `file:line` in the plan. A proto outranks everything else for gRPC; a spec or
   the code outranks examples for HTTP. Sample traffic, logs and tests help choose example values.
   They are evidence of use, never the contract.
3. **Keep what people wrote.** On an update, sync the fields the source owns and leave descriptions,
   examples, disabled flags, order, scripts and environment values alone. Report a conflict and ask.
4. **No secrets or personal data in committed files.** Everything under `postman/` and `.postman/`
   is normally committed. Tokens, passwords, keys and real people's data stay out of requests,
   descriptions, scripts, saved examples and shared environments. Write a `{{variable}}` and keep
   its value where [variables-and-secrets.md](references/variables-and-secrets.md) says. Do not
   repeat a secret you came across in chat, plans or commands.
5. **Never send without approval.** `preman run` and a script's `pm.sendRequest` are live calls. Ask
   for each request, and say whether it changes data or whether that is unknown.
   `preman list`, `preman lint` and `preman protos --check` send nothing.
6. **Write the YAML directly.** No generator, no manifest, no classic collection JSON. When the
   repository has a `*.postman_collection.json`, offer to move it over; do not do it unasked.
   Never write Postman cloud mappings.
7. **Few variables.** A value is a literal unless it changes per environment, is secret, is set by a
   script, or must stay the same across requests.
8. **Assert only what the source proves.** HTTP 200 can carry a business failure, so a bare status
   test may prove nothing.
9. **Verify, then stop.** Run the checks in [workflow.md](references/workflow.md#verify), report what
   ran and what did not, and leave the commit to the user.

## Where files go

```text
.postman/resources.yaml                               the .proto files requests use
.postman/connections.yaml                             saved databases, Kafka clusters, Redis servers
.postman/preman.yaml                                  preman's own settings; only when one is needed
postman/environments/LOCAL.environment.yaml           shared values, committed
postman/collections/<Collection>/.resources/definition.yaml
postman/collections/<Collection>/<Folder>/.resources/definition.yaml
postman/collections/<Collection>/<Folder>/<Name>.request.yaml
```

preman finds the workspace by walking up from the current directory; `-d <path>` names another one.
