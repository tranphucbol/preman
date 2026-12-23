# Issue labels

How an issue on GitHub is titled and labelled. The issue list, the triage view and the pick of what
to work on next all filter on the labels, so an issue without them is missing from every view that
matters. These rules cover issues only; pull requests are titled by
[CONTRIBUTING](../../CONTRIBUTING.md#commits), and the release notes group them by that prefix.

## Title

Say what is wrong or what a user gets, in a plain sentence, with no prefix:

- "A SQL request with a quote right after a slash fails with 'stopped answering'"
- "Show the history of a flow run next to its steps"

Not `[SQL] ...`, `[App] ...` or `feat(cli): ...`. The area label says where and the type label says
what kind, and both can be filtered; a prefix in the title cannot, and it drifts from the labels as
soon as one of them changes. The `fix: ...` form belongs to the pull request that resolves the
issue.

## Labels

Every open issue carries exactly one type and at least one area. State, severity and close reason
are added when they apply.

### Type: exactly one

| Label     | Use when                                                                   |
| --------- | -------------------------------------------------------------------------- |
| `bug`     | preman does not do what it is meant to, or does it unreliably              |
| `feature` | Something preman does not do yet, or a change to what it does              |
| `docs`    | Only documentation changes: README, `docs/guide/`, AGENTS.md, CONTRIBUTING |

Behaviour that matches the code but not what the guide or the app promises is a `bug`: the promise
counts, not the code.

### Area: one or more

| Label            | Covers                                                                                   |
| ---------------- | ---------------------------------------------------------------------------------------- |
| `area:app`       | The desktop shell and its page: windows, tabs, panels, themes, updates inside the app    |
| `area:cli`       | The `preman` command: its arguments, output, reports and exit codes                      |
| `area:mcp`       | The MCP server agents call, and its stdio bridge                                         |
| `area:http`      | HTTP requests: bodies, cookies, redirects, TLS, SSE. Also the mock servers               |
| `area:grpc`      | gRPC requests: protos, reflection, unary and streaming calls                             |
| `area:kafka`     | Kafka connections and requests                                                           |
| `area:sql`       | SQL requests on MySQL, MariaDB, TiDB, Postgres and SQLite                                |
| `area:redis`     | Redis requests                                                                           |
| `area:flows`     | Flows: their steps, runs and the data that passes between them                           |
| `area:workspace` | The files and what reads them: YAML edits, variables, connections, scripts, import, lint |
| `area:build`     | Tests, CI, packages, releases, updates as shipped, and the website                       |

Pick the area where the fix will land, not where the symptom showed. A MySQL query that fails in the
app but not on the command line is `area:sql` when the driver is at fault, and `area:app` only when
the page is. Add a second area only when the change needs both.

### State: at most one, while open

| Label             | Meaning                                                                  | Who sets it         |
| ----------------- | ------------------------------------------------------------------------ | ------------------- |
| `needs-triage`    | Nobody has checked the type, the area or whether we want it              | the issue templates |
| `needs-info`      | Cannot go on without the reporter: steps, a version, a sample workspace  | the triager         |
| `accepted`        | We want it; anyone may pick it up                                        | a maintainer only   |
| `ready-for-agent` | Accepted, and written well enough for a coding agent to build it unasked | a maintainer only   |

Triage takes `needs-triage` off once the type and area are right and the issue has a state or a
decision. `needs-info` with no answer for 14 days closes the issue; the reporter can reopen it with
what was asked. `accepted` is the decision itself: later triage does not ask again.

### Onboarding: optional

| Label              | Meaning                                                                                                          | Who sets it       |
| ------------------ | ---------------------------------------------------------------------------------------------------------------- | ----------------- |
| `good first issue` | A new contributor can start here: small, self-contained, clear expected behaviour, and a known place in the code | a maintainer only |

It sits beside the state, not in it: an issue can be `accepted` and `good first issue`, and the "at
most one state" rule does not count it. The spelling is GitHub's own, because GitHub features the
label in its list of places to start. Set it only on an issue that is `accepted` or
`ready-for-agent`, and say in the issue where to start (the file or the test to open).

### Severity: optional

| Label           | Meaning                                                                          |
| --------------- | -------------------------------------------------------------------------------- |
| `regression`    | Worked in an earlier release. Name the last good version in the issue            |
| `wrong-write`   | preman changed a file or a server when it should not have                        |
| `priority:high` | Blocks many users or keeps writing wrong data. A maintainer sets it, nobody else |

`wrong-write` covers a YAML edit that touched more than the edited value, a statement or command
that ran against a server in read-only mode, and a request sent that the user did not ask for.

Pick order among accepted work: `wrong-write`, then `regression`, then anything that stops a request
from running at all, then the rest.

### Close reason: only on closed issues

- `duplicate`: name the issue it duplicates in the closing comment; keep the one with the better
  evidence open
- `wontfix`: say why in one sentence in the closing comment, and close it as not planned

An issue fixed by a pull request needs no close label: `Fixes #N` in the pull request closes it on
merge, and that pull request is the record.

## Opening an issue

Pick the **Bug** or **Feature** template on the new issue page (`.github/ISSUE_TEMPLATE/`). Each
adds its type and `needs-triage`, so the issue shows in the triage view even if nobody labels it by
hand. Add the area if you know it; triage fixes it if not.

An issue opened by the API, `gh` or an agent gets no template. Give it the same shape (the headings
of the Bug or Feature template) and add the type, the area and `needs-triage` in the same request:

```sh
gh issue create --title "..." --body-file issue.md \
  --label bug --label area:sql --label needs-triage
```

Take passwords, tokens and private host names out of anything you paste: logs, URLs, connection
strings and workspace files all carry them.
