# Variables and secrets

## When a value is a variable

Create a variable for:

- the **target**: base URL, gRPC `host:port`, broker or database address
- **credentials**: tokens, keys, client secrets, passwords
- a value a **script sets**: a token taken from a login, an id one request creates and the next reads
- an id **several requests share** and that must stay in step

Write everything else as a literal in the request: amounts, currencies, enum values, flags, page
sizes, an id only one request uses. When unsure, use a literal.

Later wins: globals, collection variables, iteration data, environment, then `--var` and what a
script sets with `pm.variables`. A token nothing defines is an error when the request runs.

A value that is the same in every environment can be a collection variable, in the collection's
[`definition.yaml`](http.md#collection-and-folder). Folders have none.

## The shared environment

```yaml
# postman/environments/LOCAL.environment.yaml
name: LOCAL
values:
  - key: http_url
    value: "http://localhost:8080"
  - key: grpc_url
    value: "localhost:9090"
  # Secret: leave it empty here and set it in a personal environment.
  - key: access_token
    value: ""
  # Secret, as above.
  - key: signing_key
    value: ""
  # Secret, as above. The password of the orders_db connection.
  - key: orders_db_password
    value: ""
  # Shared by Create Order and Get Order, so both stay on one order.
  - key: order_id
    value: "ord-1001"
```

This file is committed. An empty entry with a comment tells the next person what to fill in.

## Where a secret goes

**A personal environment.** preman keeps it outside the checkout, so git never sees it:

```text
$XDG_CONFIG_HOME/preman/workspaces/<folder>-<hash>/environments/<name>.environment.yaml
```

`XDG_CONFIG_HOME` defaults to `~/.config`. `<folder>` is the name of the workspace folder and `<hash>`
the first 8 hex characters of the SHA-256 of its absolute path. It has the format above. A run uses
one environment, so a personal one is a full copy of the shared one with the secrets filled in, under
a name of its own such as `LOCAL-mine`.

In the desktop app, **Duplicate environment** makes that copy. Without the app, create the file with
empty secrets and let the user type them in. Do not ask for a secret in chat. Then:

```bash
preman run "Orders/Get Order" -e LOCAL-mine
```

**For one run, or in CI**, pass it from the shell or the CI secret store. The command names
the shell's variable, not the value:

```bash
preman run "Orders/Get Order" -e LOCAL --var "access_token=$ORDERS_TOKEN"
```

**A connection's password** is a `{{variable}}` in `.postman/connections.yaml`, with its value in the
personal environment. See [connections.md](connections.md).

## Leaks to look for

- A script that calls `pm.environment.set("access_token", ...)` writes the token into the environment
  file the run used. With a shared environment that file is committed. Run with a personal one, or
  with `--no-save`.
- `--save-example` stores the real response in the workspace, tokens and personal data included. Clean it
  before it is committed.
- **preman's history keeps what was sent.** Every `preman run` stores the request as it went out, tokens and
  passwords in clear, in `history.sqlite` in preman's own folder of the user, outside the repository. That
  goes for a personal environment and for `--var` too. `PREMAN_HISTORY=off` before the command keeps a run
  out of it; set it in CI. Tell the user when a real secret was sent.
- `-v` prints headers and bodies, and `preman env show` prints every value. Do not run `env show` for a
  personal environment, and do not paste such output into a commit, an issue or a chat.
- A url can hold a login: `mysql://app:password@host`. Use a variable for the password.

When a committed file already holds a secret, say which file and key, not the value. Offer to replace it
with a variable, and say that it needs changing at its source, because git history keeps it.
