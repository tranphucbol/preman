# 146: preman replaces itself in place on Windows

Status: Accepted; amends 075

## Decision

On Windows the running preman does the whole update itself, before it quits
(`apps/desktop/src/update/in_place.rs`). There is no script any more. macOS and the AppImage keep
theirs ([record 075](075-the-updater-signs-one-manifest-per-target.md)).

The order is save, swap, start, quit:

1. The page writes the open tabs and drafts. When that fails, nothing is touched.
2. The new file is compared with the signed hash once more, because it may have lain there for days, and
   stays open against writing until step 5 is done. It moves out of the staging folder to `preman.exe.new`.
3. The running `preman.exe` moves into the staging folder as `preman.exe.old`. Windows allows that
   for a running program.
4. `preman.exe.new` becomes `preman.exe`.
5. The new version is started with `--after-update` and has 30 seconds to say that it runs.
6. The old one quits. Only then does the new one look at the profile.

A file another program holds is waited for, up to five seconds a step. When a step fails, the steps before
it are undone, preman stays open, and it says what failed, that the installer on the release page helps
and what Windows answered. **Try again** uses the download that is there.

The automatic check leaves such a failure alone until preman is started again.

On every platform a downloaded update stays ready when the automatic check runs, and only a newer version
takes its place. Before, a check ten seconds after the start or two hours later put it back to an offer, and
the next press downloaded it again.

The version a restart should bring is noted in the app data before the swap. A start that is still
the older version says so once and clears the note.

An installed copy removes what earlier updates left at its next start: folders called
`.preman-update-<uuid>` and `preman.exe.new`. The folder of an update in progress is held open by its process
and is left alone.

## Rationale

v0.31.0 and v0.32.0 could not update themselves on Windows. They handed the swap to PowerShell,
started without a console, and PowerShell then ends with code 0 without running the script. preman
quit, nothing was replaced, and the next start offered the same update.

Starting PowerShell with a console would have been the one-line fix. It keeps what made the
fault silent: once the app has quit nobody is there to report a failure, and a company's policy
or an antivirus may stop a hidden PowerShell script at any time.

Running the NSIS installer instead would also renew the files beside `preman.exe` and the version in
**Apps & features**. For this per-user installer the UAC prompt record 075 feared does not come. But it needs a
new payload in the signed manifest, and it too works after preman has gone.

The new version waits for a pipe to close and not for a process id. The pipe closes when the old process has
ended, however it ends, and an id can be given to another process.

## Consequences

- People on v0.32.0 and earlier have to run the installer once. No release can change what those versions do.
- Every later version has to understand `--after-update`: say `ready` on its output, then wait for its input to
  close. An older version would never be started this way, because an update is always newer.
- Between steps 3 and 4 there is no `preman.exe`. When the power goes in that moment, preman does not
  start and the installer has to be run. Step 2 comes first to keep that moment to one rename.
- A new version that says it runs and fails later is not undone.
- The replaced version stays on the disk (about 90 MB) until the next start has removed it. While an MCP
  bridge still runs from it, it stays until a start after that one.
- The update still replaces only `preman.exe`, so the version in **Apps & features** and the files beside
  it are the installer's.
- The windows job in CI runs the updater's tests, with a program that replaces itself.
