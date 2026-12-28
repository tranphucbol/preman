# Updating the skill

`skills/preman/` teaches coding agents to use preman, and every build of preman carries it (records
[147](../decisions/147-the-skill-ships-inside-preman.md) and
[148](../decisions/148-one-skill-named-preman.md)). An agent that reads it may never hear of a feature that
is not in it. This page is for whoever changes preman.

## Does your change need it?

Ask: would an agent now write a file differently, type another command, or be wrong about what happens?

- **Yes**: a request kind or field, a command or option, a flow block, what the mock answers, an MCP tool, a lint
  rule, an exit code, a default.
- **No**: how the app looks, speed, a refactoring, a fix that makes preman do what the skill already says.

When the answer is no for a change that looks like a yes, say why in one line of the pull request.

## Which file?

| You changed                               | Change                                                                                   |
| ----------------------------------------- | ---------------------------------------------------------------------------------------- |
| a field or a lint rule of a request kind  | that kind's page: `http.md`, `grpc.md`, `sql.md`, `kafka.md`, `redis.md`, `websocket.md` |
| a saved connection                        | `connections.md`                                                                         |
| what a script can do                      | `scripts.md`                                                                             |
| where variables and secrets come from     | `variables-and-secrets.md`                                                               |
| a flow block, `preman flow`               | `flows.md`                                                                               |
| the mock server, example responses        | `mock.md`                                                                                |
| an option of `preman run`, an exit code   | `running.md`                                                                             |
| an MCP tool or a switch in Settings → MCP | `mcp.md`, when the tool changes how an agent should work                                 |
| how files are planned, written, checked   | `workflow.md`                                                                            |
| a new kind of work                        | a new page, its row in `SKILL.md`, and its line in `EMBEDDED` in `skill.rs`              |

The pages are in `skills/preman/references/`, and `skill.rs` is in `crates/preman-skill/src/`. `SKILL.md` only sends
an agent to the right page, says what a command does to the world, and holds the rules for all work. A detail of one
feature does not belong there: every task pays for it.

## How to write it

- A page starts with what the feature is in a sentence or two. Then comes a whole file an agent can copy, then the
  commands, then what surprises people.
- Try it before you write it down. The code decides, not the guide.
- Put in what an agent gets wrong without it. Leave out what `--help`, lint or an MCP tool's description already says.
- Say what the feature cannot do, and what needs the app to be open.
- Say of each command whether it sends something, changes data or shows secrets.

## Prove the examples

The tests write every example into one workspace and run preman on it, so an example has to say which file it is:

- `yaml` and `proto` blocks start with `# <path>` or `// <path>`, `js` blocks with `// <path>`;
- a `json` block, which has no comments, names the path on its fence: ` ```json postman/flows/Name.flow `;
- a `bash` block holds commands that run in that workspace. A `text` block is a fragment nobody checks: use few.

```sh
cargo xtask test -p preman-skill   # every page is embedded and linked, links work, sizes hold
cargo xtask test -p preman         # examples pass lint, commands exist and run, features are covered
cargo xtask test -p preman-desktop # when mcp.md changed: every tool it names exists
```

`apps/cli/tests/skill_coverage.rs` fails for a command, a request kind or a page of the guide the skill does not
know. Teach it, or add it to the list in that file with the reason.

What no test sees: a sentence that is no longer true. Search the skill for the word you changed.

## Limits

- The description in `SKILL.md`: at most 1,024 characters, without `:`, `<`, `>` and `#`. Every session of every user
  loads it, so it grows only when a kind of work is new.
- `SKILL.md` and each page: at most 8 KB. A page over 100 lines has a list of its sections.
- Every page is linked from `SKILL.md`; an agent does not follow a chain of links.

## Privacy

The skill is public and is copied to other people's machines. Use made-up services, hosts, names and ids, as the
order service in the examples. Nothing from a company, from real traffic, or from a skill that is not public.

## Version

There is nothing to bump. The skill carries preman's own version, and the app and `preman skill install` replace a
copy its owner did not change.

## What the tests do not prove

They prove that the examples and commands are valid, not that an agent works better with the skill: nobody has measured
that. To compare, give an agent the same small task with and without the skill, and see what `preman lint --strict`,
`preman flow lint` and `preman mock routes` say of the files it wrote.
