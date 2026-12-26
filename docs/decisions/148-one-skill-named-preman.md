# 148: One skill, named preman, that routes to a page per feature

Status: Accepted

## Decision

The skill preman ships (record 147) is called `preman`, no longer `preman-collection`. Its source is
`skills/preman/`. It covers everything an agent can do with preman: requests of every kind, saved connections,
scripts, flows, the mock server, running and reporting, and when to use the app's MCP tools.

- **`SKILL.md` is a router.** A table has a row for each kind of work: the file to write, the page to read, and the
  command that checks it without sending anything. A second table says what each command does outside the
  workspace. Then come the rules that hold for all work. What one feature needs is only in that feature's page.
- **One page per feature, all of one shape**: a complete file first, then the commands, then what surprises people.
- **A page says what each surface cannot do.** No command creates a flow, the mock server speaks HTTP only, and the
  MCP tools need the open app. An agent that is promised more invents the rest.
- **Tests hold the coverage.** `crates/preman-skill/tests/embedded.rs` checks that `SKILL.md` links every page, and
  the size of both. `apps/cli/tests/skill_examples.rs` lints every example, also flows, example responses and code
  mocks, and runs the example flow against `preman mock`. `skill_coverage.rs` beside it fails when a command, a
  request kind or a page of the guide is neither in the skill nor in a list of exceptions that says why. A test of
  the MCP server checks that the tools the skill names exist.
- **A change to a feature updates the skill in the same pull request.** `AGENTS.md` has the rule, and
  `docs/process/updating-the-skill.md` says how.

## Rationale

The skill knew requests well and nothing of flows and the mock server, so an agent asked for one had to guess the
file format. The old name would have been wrong as soon as those were in, and `preman skill install` already
implies the new one. The rename is free now: no released preman has the `skill` command, so no
released preman has installed the old folder.

Rejected:

- **Keeping the old name.** After a release, a rename leaves the old folder on every machine unless preman learns
  its former names, so later is worse than now.
- **Several skills**, for requests, flows and the mock. Each has a description that every session loads, a folder
  and a state to install and update, and "mock this API and chain two calls" would need all of them. The table
  already keeps a page out of the context until it is needed.
- **A second reference in the skill**, with every option, block and lint rule. The command describes itself
  with `--help`, and an agent reads slower and pays more for each line it did not need.
- **A CI rule that a code change must touch the skill.** Most changes do not need to, and people learn to get around
  a rule that is usually wrong.

## Consequences

- `SKILL.md` grows by about 3 KB, and the description every session loads by some 160 characters. A task in one
  feature reads about as much as before.
- The binary grows by about 40 KB more.
- Someone who built `main` and installed `preman-collection` has to delete that folder by hand.
- Whether an agent works better with the skill has not been measured. The tests prove only that its examples and
  commands are valid.
- The tests see that a command is named, not that what is said about it is right. A command that keeps its name and
  changes its meaning is for the rule in `AGENTS.md`, and for the reviewer.
- The format of a flow was worked out from samples (record 104). The skill teaches an agent to write what preman
  reads, and says that Postman may not open it.
