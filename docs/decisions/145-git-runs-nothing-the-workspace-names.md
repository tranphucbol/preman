# 145: Git Runs Nothing the Workspace Names

Status: Accepted

## Decision

Opening, watching or listing a workspace never runs a program that its files or its `.git` folder
name. Programs from the user's own git config, the system's or the home folder's, still run.

`crates/preman-api/src/git.rs` is the one place that starts git. It lists the config with the place
each value comes from, which runs nothing, and then runs `git status` with a `-c` value for each
program the repository names: the user's own value, or none.

| What can name a program                                 | What stops it                                               |
| ------------------------------------------------------- | ----------------------------------------------------------- |
| `core.fsmonitor`                                        | Set to the user's own value or `false` on every index read  |
| `filter.<name>.clean` and `.process`                    | Set to the user's own value or nothing, and not required    |
| `lfs.extension.<name>.clean`, which Git LFS runs        | No filter runs in a repository that has one                 |
| A hook on the index, by folder, `core.hooksPath` or key | `GIT_OPTIONAL_LOCKS=0`: the index is not written            |
| A partial clone's remote, for an object that is missing | `GIT_NO_LAZY_FETCH=1`, and `GIT_ALLOW_PROTOCOL` for old git |
| A submodule's own config                                | Git stays out; preman reads each submodule the same way     |
| A folder laid out as a git folder, which a clone brings | `safe.bareRepository=explicit`, and all of the above        |
| A relative or empty `PATH` entry                        | Left out, both to find git and in the `PATH` git is given   |

Includes, a worktree's config, a `.git` file that points elsewhere, `core.worktree` and alternates
start nothing themselves. The config they lead to is in the list and is treated as the repository's.

What `git lfs install --local` writes may run, by its exact text, because it names the user's own
Git LFS.

A value whose place git calls "unknown" counts as the repository's. Apple's git says that of the
config inside its own folder.

A read has 30 seconds as a whole, where each call had five, and a workspace has one read at a time.
The page does not wait for the first one before it shows the next change or another workspace.
Submodules are read eight at a time. When the time is up before all were read, the marks found so far
stay and the status carries a warning.

When the config cannot be listed, or a filter's name cannot be written on git's command line (it
has an `=` or is not UTF-8), there are no marks.

## Rationale

A `.git` folder in a zip or a shared folder comes with its sender's config. Git's `safe.directory`
does not help: the person who unpacks the zip owns the files. Git itself reads `safe.directory` and
a few other keys only from the user's own config and calls that protected configuration. This
decision applies the same line to the keys that name programs.

Four other ways were weighed.

- **A question before a folder is trusted**, as editors ask. It is the complete answer for an app
  that runs a project's tasks. preman needs only the marks, and people learn to agree to a question
  that comes with every folder.
- **No filters at all**, the user's included. Every Git LFS file that was touched, and all of them
  right after a clone, would be marked as modified.
- **A git folder of preman's own** that borrows the index and the objects, with only known keys
  copied to its config. It would also hold against a key git adds later. It breaks split indexes and
  sparse checkouts and gives up the user's file monitor.
- **A git library** in place of the program. It would have to match filters, line endings, sparse
  checkouts and the untracked cache, for one row of marks.

## Consequences

- One mark can be wrong. A filter only the repository's config names, as git-crypt sets up, does not
  run. A file it applies to is marked as modified, though nothing in it changed, whenever git has to
  compare it: after it was touched, and also in a fresh clone or checkout nobody touched, because git
  does not trust a file written in the same moment as its index. The mark goes when git itself
  refreshes the index. The status carries a warning that names the filter, which the page does not
  show yet. The same filter in the user's own config makes the mark right again.
- The same happens to the files of the user's own Git LFS, and of every other filter, in a repository
  whose config has an `lfs.extension`. The warning gives that as the reason.
- In a partial clone, git cannot fetch the old text of a renamed file. preman then asks once more
  without renames: the file shows as deleted and added.
- The list of keys is for git up to 2.54. A later git can add a way to run a program, as 2.54 added
  hooks in the config, and this record has to be read again for it.
- A file monitor that only the repository turns on, git's own included, is not used. The marks are
  the same and come later in a very large repository.
- The index is not written, so a file that was touched but not changed is compared again on every
  read, until git itself refreshes the index, as `git status` in a terminal does. Before, the first
  read that finished in time did that. This is what the longer limit is for: after another tool
  rewrote 50,000 files, the first read took 6 seconds and each later one 1.6.
- A read is slower. Measured on a busy ten-core Mac, before and after:

  | Repository           | Before | After                        |
  | -------------------- | ------ | ---------------------------- |
  | Small                | 35 ms  | 50 ms                        |
  | 50,000 files, clean  | 90 ms  | 130 ms                       |
  | 5,000 touched files  | 60 ms  | 240 ms, until git refreshes  |
  | 50,000 touched files | 90 ms  | 1600 ms, until git refreshes |
  | 20 submodules        | 170 ms | 300 to 400 ms                |
  | 60 submodules        | 500 ms | 700 to 1300 ms               |

- With every core busy, submodules are far slower than that, because each one starts three processes
  of its own: 20 took 4 to 20 seconds, against 0.3 to 7 before, and 60 took 5 to 32, against 0.7
  to 2. In four reads of 60 the time ran out and marks were missing, which never happened before.
  The status then carries the warning, which the page does not show yet.
- The app keeps one of its runtime threads for a read until it ends, also after another workspace
  was opened.
- A submodule whose own status fails has no mark, and nothing says so.
- Marks need git 2.26 or newer.
- In a workspace with more than 4 MB of index entries, a submodule with uncommitted changes no
  longer marks the collection above it. A new commit in it still does, even in one git was told to
  ignore.
