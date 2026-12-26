# 147: The skill for coding agents ships inside preman

Status: Accepted, amended by 148

## Decision

preman carries its own skill for coding agents, `preman-collection`, and `preman skill install` writes it
where the agents look. The skill's source is `skills/preman-collection/`. It is compiled into the binary.

`crates/preman-skill` holds the logic: which agents are here, which folder each one reads, what is in
that folder now, and install, update and remove. It prints and asks nothing, so the desktop app can use
it as the CLI does.

- **Two folders serve four agents.** Claude Code reads `.claude/skills`. Codex, Cursor and OpenCode
  share `.agents/skills`. Both exist in the home folder and, with `--project`, in a repository.
- **preman remembers what it wrote.** `.preman-skill.json` in the installed folder holds the preman version and
  a SHA-256 of each file, computed with line endings evened out. A folder that still matches may be
  updated or removed. One that does not is the person's, and needs `--force`.
- **Files a person added stay**, on an update, with `--force` and on removal.
- **The disk says what is there, not a list of names.** On most Macs and on Windows `skill.md` is `SKILL.md`, and on
  a Mac two Unicode forms of a name are one file. So preman looks up each path it ships, the manifest's too, and
  anything there that it did not write is in the way and needs `--force`. A link with such a name is too.
- **Every file is written as a new one**, in a folder preman just made. Writing fails when the name is taken, by a
  file or by a link, so nothing is written over and nothing is written through a link a repository carries.
- **Nothing goes through a link to the skill.** When the skill folder is a symbolic link, preman leaves it
  alone, and `--force` replaces or removes the link only. A linked `skills` folder in the home folder is
  followed, because people keep their settings that way. In a repository it is refused when it leads out of it.
- **A whole folder is swapped.** The new one is built beside the old one, then two renames put it in place. A step
  that fails puts the old one back. After a crash between the renames, the next change does. When another tool has
  made a new folder there meanwhile, the saved one is deleted only if every file in it is preman's or is in the
  new folder as well. Otherwise the change stops and names the folder and the files.
- **One preman at a time changes a folder.** To a second one, a swap under way looks like a crash to clean up
  after. A lock the system releases when its holder ends keeps them apart: on the `skills` folder itself, and on
  Windows, which locks no folders, on a file that is gone when it is closed. One that a power cut left is empty
  and is used again. A link or a person's file of that name is held as it is, never followed and never deleted.
  After three seconds of waiting it is an error.
- **A second call only updates.** The desktop app updates an untouched older copy by itself when it starts, and
  `update` is for that: it never installs where nothing was, never forces, and in every state but an older
  copy it leaves the skill as it is. `install` would bring back a skill the person removed.
- **A changed copy says whether there is anything to offer**: only when this build's skill is another one than the
  copy started from, and not an earlier one. Most releases leave the skill as it is.
- **The app keeps a copy up to date.** Settings → MCP installs, updates and removes the skill in the home folder,
  in the tab of the agent it is for. Every start calls `update` for both folders, on a thread of its own, so the
  window never waits for it. A repository's copy is left alone. A changed copy with something to offer waits for
  the person: MCP is marked `new` in the list of settings, and replacing or removing the copy asks first. An
  update that fails is a warning in the log and a line in the agent's tab that says why. Opening the settings
  tries it again, so the line goes once the cause is gone.
- **A yes counts only for what was asked.** The app sends the state its question described back with the answer, and
  `install_over` and `remove_over` refuse when another one is in place. `force` alone would let a yes to removing a
  link delete the folder that took its place meanwhile. The state names the changed files, not what is in them, so
  one more edit to a file already named is not noticed.

The skill's examples are tested. `apps/cli/tests/skill_examples.rs` writes every YAML and proto block to one
throwaway workspace and runs `preman list`, `preman lint --strict` and `preman protos --check` over it. It then runs
every command line of the skill on that workspace. Lines that need a server are not run: for a `preman run` the test
checks that the request exists, and for the rest that the help has the command and its options.

## Rationale

An agent that writes preman's files from memory writes Postman's older formats, or fields preman ignores.
A skill repairs that only when it describes the preman that will run the files.

Embedding it ties the two together: one version number, no network, no second download to trust.

Rejected:

- **Downloading the skill from the repository.** It would describe the newest preman, not the installed
  one, and fail offline or behind a proxy.
- **Leaving it to a skill manager such as `npx skills`.** It needs Node and the network, copies the newest
  commit, and offers the two skills in `.agents/skills`, which are for people who work on preman, beside this one.
- **Shipping the files next to the binary.** `cargo install` and a binary copied by hand would lose them, and
  every package would need one more thing to carry.
- **A symbolic link from the agents' folder to preman's copy.** It would update itself, but Windows asks
  for a privilege to create one, and a repository cannot commit it.
- **A folder for each agent.** Cursor and OpenCode have folders of their own, but they read the shared one too.
  The same skill in both would only be one more copy to keep up to date.
- **Updating the skill whenever the CLI runs.** A command that sends a request should not write to an
  agent's settings. The app may, as it does with its copy of the command (record 102): the person asked it for the
  skill once, and its settings show what is there.
- **Asking before every update in the app.** The question has one sensible answer when nobody changed the copy, and
  until it is given the agent works from an older skill.

## Consequences

- The app writes to an agent's folder without asking each time. Its log names every folder it updated.
- The binary grows by the size of the skill, about 35 KB.
- A correction to the skill reaches people with the next release, when they start the app, or
  run `preman skill install` again. The CLI does not remind them; `preman skill` shows an older copy as `older`.
- A network disk that has no locks is used without one.
- A change to the request files or to a command has to change the skill in the same pull request. The test
  catches an example that stops working and a command that is gone. It cannot catch a wrong sentence, or a new
  feature the skill does not mention.
- A file the person saves into the skill folder during the swap itself, a few milliseconds, can be lost.
- Codex, Cursor and OpenCode cannot be told apart once installed. Removing the skill for one removes it for all
  three, and the output names them.
- The folders are other programs' conventions and may move. They are in one file, `src/agent.rs`.
- `.preman-skill.json` is committed with a `--project` install.
