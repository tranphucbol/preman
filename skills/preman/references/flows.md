# Flows

A flow chains saved requests: one block's answer feeds the next. It is one JSON file, `postman/flows/<Name>.flow`.
**No command creates or edits a flow: write the file.** The canvas and the [MCP tools](mcp.md) need the desktop app.
For order alone, a [folder run](running.md#a-folder-or-a-collection) is simpler.

1. [A whole flow](#a-whole-flow)
2. [Blocks and wires](#blocks-and-wires)
3. [Other blocks](#other-blocks)
4. [Inputs and scenarios](#inputs-and-scenarios)
5. [Check it](#check-it)
6. [Run it](#run-it)

## A whole flow

This creates an order and reads it back by the answer's `id`. Both requests are files:

```json postman/flows/Create then read.flow
{
  "version": 1,
  "name": "Create then read",
  "flow": {
    "nodes": {
      "start001": {
        "type": "ev/endpoint@3",
        "pos": { "x": 0, "y": 0 },
        "config": { "inputs": [] }
      },
      "create01": {
        "type": "task/http-request@2",
        "pos": { "x": 350, "y": 0 },
        "config": {
          "element": {
            "name": "Create Order",
            "method": "POST",
            "path": "postman/collections/Orders/Create Order.request.yaml"
          },
          "requestVariables": [],
          "scriptsModifyEnvVars": false
        }
      },
      "read0001": {
        "type": "task/http-request@2",
        "pos": { "x": 700, "y": 0 },
        "config": {
          "element": {
            "name": "Get Order",
            "method": "GET",
            "path": "postman/collections/Orders/Get Order.request.yaml"
          },
          "requestVariables": [
            {
              "id": "orderid1",
              "type": "value/reference@2",
              "kind": "reference",
              "key": "order_id",
              "value": "body.id"
            }
          ],
          "scriptsModifyEnvVars": false
        }
      },
      "output01": {
        "type": "ev/output@2",
        "pos": { "x": 1050, "y": 0 },
        "config": { "outputs": [{ "id": "order001", "key": "order" }] }
      }
    },
    "connections": {
      "wire0001": {
        "source": "start001",
        "sourcePort": "success",
        "target": "create01",
        "targetPort": "@"
      },
      "wire0002": {
        "source": "create01",
        "sourcePort": "success",
        "target": "read0001",
        "targetPort": "requestVariables|orderid1"
      },
      "wire0003": {
        "source": "read0001",
        "sourcePort": "success",
        "target": "output01",
        "targetPort": "outputs|order001"
      }
    }
  }
}
```

## Blocks and wires

- A node's key is its id: 8 letters or digits. `pos` is its place on the canvas.
- A wire goes from `source` and `sourcePort` to `target` and `targetPort`. An output may feed several blocks. The port
  of a list's entry is `<list>|<entry id>`: `requestVariables|orderid1` and `outputs|order001`.
- **Request**, `task/http-request@2`, runs a saved request of any kind. `element` names it by file path; only HTTP has a
  `method`. Each `{{variable}}` of the request is an input. List only the ones you wire: the others keep their value
  from `--var` and the environment. The input `@` only makes the block wait.
- `success` carries `{ status, statusText, headers, body, time, tests }`, and `value` is a path in that: `body.id`,
  `body.items[0].sku`. An empty `value` takes the whole packet. `body` is the message for gRPC, the reply for Redis,
  and a list for a gRPC stream, SQL (rows), Kafka (records) and WebSocket (received messages). A WebSocket's `status` is
  its close code, and `close` is `{ code, reason, endedBy }`.
- `failure` carries the same and `error`, when the call fails or its status is not 2xx. Unwired, that ends the run
  with exit `2` or `3`. A failed `pm.test` ends it with exit `4`, unless the block has `ignoreTestResults: true`.
- `scriptsModifyEnvVars: false` keeps what a script sets with `pm.environment.set` out of the environment file, and
  away from the next block too. Pass the value over a wire.

## Other blocks

| Block                           | `config`                                    | In                | Out                           |
| ------------------------------- | ------------------------------------------- | ----------------- | ----------------------------- |
| Evaluate, `logic/manipulate@1`  | `language: "ts"`, `tscript`, `variables`    | `variables\|<id>` | `out`                         |
| If, `preman/if@1`               | `language: "ts"`, `expression`, `variables` | `data`, variables | `then`, `else`                |
| Condition, `preman/condition@1` | `language: "ts"`, `conditions`, `variables` | `data`, variables | `conditions\|<id>`, `default` |
| Validate, `preman/validate@1`   | `schema`, a JSON Schema                     | `data`            | `pass`, `fail`                |
| Delay, `preman/delay@1`         | `ms`                                        | `in`              | `out`                         |
| OR, `preman/or@1`               |                                             | `a`, `b`          | `out`, the first to come      |
| For, `preman/for@1`             |                                             | `list`            | `item`, once per item         |
| Collect, `preman/collect@1`     |                                             | `item`            | `list`, in loop order         |
| Module, `system/module@1`       | `flowId`, a path from this file's folder    | `inputs\|<id>`    | `outputs\|<id>`               |

- A script reads each entry of `variables` by its `key`; the entry looks like one of `requestVariables`. The last
  statement of `tscript` is the result. An `expression` also reads `data`, and may use `pm.test`.
- An entry of `conditions` is `{ id, title, expression }`; the first true one gets `data`.
- **A branch not taken skips every block it leads to, also one that another branch feeds.** Give each branch its own
  Output, or join them with OR.
- Postman may not open a flow with a `preman/…` block.

Ask for one other block; the whole list is 32 KB:

```bash
preman flow kinds                            # every kind, one line each
```

```text
preman flow kinds --json | jq '.[] | select(.typeId == "preman/repeat@1") | {inputs, outputs, fields}'
```

## Inputs and scenarios

A Start input is an entry of its `inputs`, `{ "id": "insku001", "type": "value/reference@2", "key": "sku" }`, and leaves
Start at `output|insku001`. It has no default: a run gives it with `--input sku=tea-250g`, always as text, or with
`--scenario tea`, which can hold a number or a list. Scenarios stand beside `nodes` in `flow`:

```text
"scenarios": {
  "scentea1": {
    "name": "tea",
    "data": { "rowsku01": { "id": "rowsku01", "key": "sku", "value": "tea-250g" } }
  }
}
```

A wired input without a value stops the run: `Start never emitted "sku"`.

## Check it

```bash
preman flow list                             # every flow, its inputs and scenarios
preman flow lint "Create then read"          # wires it without running it
```

Lint finds a port or a request that does not exist, and an unknown block kind, a warning when no run reaches it.
**It accepts a path the answer does not have**, such as `body.order_id`: run the flow. `preman lint` does not read flows.

## Run it

Start the [mock](mock.md#run-it) first, with an example for each HTTP request. A flow has no `--url`: set the
variable its requests take the origin from.

```bash
preman flow run "Create then read" -e LOCAL --var http_url=http://127.0.0.1:4010 --no-save
preman flow runs                             # kept runs
preman flow log last                         # one run again, block by block; --node picks a block
```

A run prints a line per block, then `Completed in …` or why it stopped. Only blocks that ran are
listed: look for the Output. [Exit codes](running.md#exit-codes) are those of any run.

**A flow run is a live call, so ask first**, unless every request goes to your mock. Only HTTP can go to a mock: other
kinds reach their real servers. What Kafka publishes and Redis writes stays. A SQL write is rolled back,
and [a `DROP` on MySQL, MariaDB or TiDB is refused](sql.md#reading-and-writing).
