# preman over MCP

The desktop app can offer its tools to an agent. They are there only while the app is open and its user has turned on
**Settings → MCP → Serve agents**. When you do not have them, work with files and the `preman` command: only the
rows marked "app only" are lost. Do not ask the user to turn the server on for anything else.

The tools describe their own parameters. This page says when to use them.

## Files, commands or tools

| To do                                    | Without MCP                       | With MCP                                  |
| ---------------------------------------- | --------------------------------- | ----------------------------------------- |
| Write or change many requests            | write the files                   | the same: write the files                 |
| Offer a change for the user to look at   | show it in chat                   | `create_request`, `edit_tab`: a draft     |
| See the tab the user is on               | app only                          | `list_tabs`, `read_tab`                   |
| Run a request                            | `preman run`                      | `run`, or `send_tab` for an unsaved draft |
| Build a flow                             | write the `.flow` file            | `create_flow`, then `edit_flow`           |
| Read a block's ports and fields          | `preman flow kinds --json`, 32 KB | `list_flow_kinds`                         |
| Check and run a flow                     | `preman flow lint`, `flow run`    | `lint_flow`, `run_flow`                   |
| Start and stop the mock server           | `preman mock` in the background   | `start_mock`, `stop_mock`                 |
| Write an example response or a code mock | write the files                   | the same: no tool writes them             |
| See the topics of a Kafka cluster        | app only                          | `describe_topic`, a live call             |
| See what was sent before                 | app only                          | `list_history`, `read_history`            |
| Delete a request or a flow               | delete the file, after a yes      | the same: no tool deletes them            |

## What the switches mean

A tool that is missing is switched off in Settings → MCP: tell the user which switch, and go on with files meanwhile.

- **Edit** is off at first. It holds every tool that writes, connections and flows too.
- **Run** is on at first. That is not an approval: ask before a live call, as for `preman run`.
- **Write the collection when asked** lets a tool write request, flow and connection files at once. Off, such a tool
  is refused, and a request can still be a draft.

## What to know before using them

- `create_request`, `edit_tab` and `write_request` make a **draft**: no file changes until the user saves it, so
  `preman lint` and `git status` do not see it. `set_variable`, `import_request` and
  `create_request` with `mode: collection` write the file.
- `create_flow`, `edit_flow` and the connection tools write at once; they have no draft. Put them in the plan.
- `edit_tab` takes the `revision` that `read_tab` gave, and is refused when the text changed since.
- `run`, `send_tab` and `run_flow` use SQL and Redis read-only, whatever the request allows. A write needs
  `preman run`, and a SQL write `--commit` too. **Nothing else is held back**: a Kafka producer publishes, and an HTTP or
  gRPC call does what it does.
- `run` uses the environment chosen in the window. Pass `environment` to be sure, and `purpose` to say why.
- `run` answers the first 32 KiB of a body; `read_body` reads on, and `wait_run` picks up a run that takes longer.
- `run` answers a stream's or a WebSocket's messages as `frames`, and how a WebSocket closed as `close`. It sends the
  messages in the request's `preman.send`. A connection the user opened is out of reach, and `cancel_run` stops only
  runs an agent started.
- `workspace` can be left out when the window shows the right one. `list_workspaces` shows which ones there are.
- Headers, metadata and url parameters that look secret by their name, and a url's login, are `••••••` in every answer; the
  name stays, so you can see that one was sent. That is a guess and misses some, so treat every answer as private. Leave
  a line with `••••••` and its name as they are when you write a request back: the value is kept. Anywhere else the mask is
  refused. When it is, or when the tab has unsaved changes, use `edit_tab`. Do not ask the user for the value; a `{{variable}}` is better.
- `import_request` with a url that has a login needs a `name`.
- The app's mock and one started with `preman mock` are separate servers with their own ports.
