# preman's skill for coding agents

preman carries a skill, `preman-collection`: instructions that teach a coding agent to write and check
preman requests. With it, "add requests for the orders API" makes the agent read the spec, the proto
or the code, propose a plan, write the YAML after you agree and run `preman lint` over it. One command
installs it:

```sh
preman skill install
```

```text
installed preman-collection 0.33.0 for Claude Code in ~/.claude/skills/preman-collection
installed preman-collection 0.33.0 for Codex, Cursor and OpenCode in ~/.agents/skills/preman-collection
```

In the desktop app, open **Settings → MCP**, pick your agent under **Connect an agent** and press
**Install skill**. The server can stay off.

The skill is part of preman, so this needs no network, and what it teaches is what your
version does. [Decision 147](../decisions/147-the-skill-ships-inside-preman.md) explains why it is
built this way.

A running agent may need a restart, or a new session, before it lists the skill.

## Where it goes

| Agent                   | Your home folder   | One repository, with `--project` |
| ----------------------- | ------------------ | -------------------------------- |
| Claude Code             | `~/.claude/skills` | `.claude/skills`                 |
| Codex, Cursor, OpenCode | `~/.agents/skills` | `.agents/skills`                 |

On Windows `~` is your user folder, `%USERPROFILE%`. When `CLAUDE_CONFIG_DIR` is set, Claude Code reads
that folder instead of `~/.claude`, and so does preman. The app sees the variable only when it is set for
the whole system, not in a shell's profile.

Without `--agent`, preman installs for the agents it finds: one whose settings folder exists, or whose
command is on your `PATH`. When it finds none, it says so and lists the choices. Name an agent to skip
the search, and repeat the option for several:

```sh
preman skill install --agent claude
preman skill install --agent codex --agent opencode
```

Codex, Cursor and OpenCode read the same folder, so installing for one of them installs for all three,
and removing does too. Cursor and OpenCode also read Claude Code's folder.

`--project` puts the skill into the repository you are in, from any folder of it. Commit it there and
everyone who works in the repository has it:

```sh
preman skill install --project
```

## Seeing and updating it

`preman skill` shows what each agent has. Add `--project` for the repository you are in:

```sh
preman skill
```

After you update preman, run `preman skill install` again. A copy from an older version is replaced,
as long as nobody changed it.

The desktop app does this for you. Each time it starts, it brings a copy in your home folder up to its
own version, as long as nobody changed it. It never installs a skill you did not ask for, and it leaves
a repository's copy alone. If the update fails, the agent's tab in **Settings → MCP** says why. Opening
Settings tries it again.

## A copy you changed

preman keeps a list of what it wrote in `.preman-skill.json`, beside the skill. A copy that no longer
matches the list is yours, and neither `install` nor `remove` touches it. The error names the files:

```text
error: the skill was not installed
~/.claude/skills/preman-collection
  changed since preman wrote it: SKILL.md
  --force overwrites or removes these files; files you added stay
```

`--force` replaces or removes that copy. The same goes for a folder of that name preman did not write,
and for a file of yours in the place of one of the skill's. On most Macs and on Windows that includes a
name that differs only in upper and lower case, such as `skill.md`.
`install` also leaves a copy from a newer preman alone unless you pass `--force`. Files you added to the
folder always stay. `preman skill` says when this preman has a newer skill than the one you changed.

When the skill's folder is a symbolic link, preman writes nothing through it and deletes nothing behind
it. `--force` then replaces or removes the link, and what it points at stays as it was.

The app asks before it replaces or removes any of these, and says what is lost. If something else
is there by the time you answer, the answer does nothing. The tab then shows what is there now. When the
app has a later skill than the one you changed, **MCP** in the list of settings is marked `new` and the
agent's tab has **Update skill…**. A folder preman did not write, or a link without this version's skill
behind it, has **Install skill…** instead.

## Removing it

```sh
preman skill remove                    # every copy in your home folder
preman skill remove --agent claude
preman skill remove --project
```

In the app, **Remove** in the agent's tab does the same for your home folder.

`preman skill --help` lists every option, and [the reference](../reference.md#skill) has the exit codes.

To let an agent run the requests as well, see [Agents over MCP](mcp.md).
