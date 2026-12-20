# 135: The AppImage tells AppImage managers where its updates are

Status: Proposed; amends 075

## Decision

The released AppImage carries AppImage update information, and every release publishes the `.zsync`
it points at (issue #88), so AppImageUpdate, AppManager and the other AppImage managers find and
apply a new release without preman's own updater.

- **The information is `gh-releases-zsync` on the latest release.** release.yml's Linux build sets
  `LDAI_UPDATE_INFORMATION` to
  `gh-releases-zsync|<owner>|<repo>|latest|preman-desktop-*-<target>.AppImage.zsync`, which
  linuxdeploy's AppImage plugin embeds in the AppImage's `.upd_info` section. The owner and the
  repository are the workflow's own, so a fork's build points at the fork.
- **The desktop entry gives the version.** `LINUXDEPLOY_OUTPUT_VERSION` is the tag's version, and
  the plugin writes it as `X-AppImage-Version` into the desktop entry at the root of the AppImage.
- **The `.zsync` is made for the published name.** appimagetool writes a `.zsync` for the name Tauri
  gave the file, `preman_<version>_<arch>.AppImage`, into `apps/desktop/` where the build runs,
  and a `.zsync` names the file it describes, so that one is left behind unpublished.
  `Stage the bundles` renames the AppImage, then `apps/desktop/scripts/appimage-zsync.sh` checks
  the embedded information matches the name and the desktop entry gives the version, and runs
  `zsyncmake` on the renamed file. The release publishes it with the other bundles.
- **Preman's own updater is unchanged.** The update payload is the same AppImage, update
  information included, and its manifest is signed after it is built, so 075's signature covers
  it. The payload is `preman-<version>-linux-<arch>.AppImage`, which the embedded pattern never
  matches, so a manager fetches the `.zsync` of the bundle and never the payload.

## Rationale

People who keep AppImages under a manager expect the AppImage to say where its updates are: the
manager reads the `.upd_info` section, compares the `.zsync`'s checksum with the file it has, and
downloads only the blocks that differ. Without it the manager lists preman as not updatable, and
the user is left with preman's own updater for that one app.

The information is embedded at build time and is part of the file, so it is chosen once for every
AppImage the release ships. `latest` follows GitHub's latest release, which is never a prerelease,
the same rule 075 keeps for the manifests. `zsync|<url>` would pin one URL per file and need a
stable name that GitHub's `releases/latest/download/` gives only for a file of the same name in
every release, which the versioned bundle names are not.

The X-AppImage keys the issue also lists (`Name`, `Homepage`, `Arch`, `UpdateURL`) would need a
desktop template of our own, which Tauri shares between the `.deb` and the AppImage. Managers read
the embedded information first, so they are left out.

## Consequences

A Linux user can now update the AppImage two ways, and they verify differently: preman's updater
checks the manifest's Ed25519 signature (054), an AppImage manager checks the `.zsync`'s SHA-1 of
a file it fetched from the same GitHub release over TLS. A manager trusts the release page; it
does not check preman's signature. Both write the same file, so whichever runs first wins and the
other finds nothing newer. A manager that runs the AppImage extracted or in a sandbox leaves
`$APPIMAGE` unset, and preman's updater then reports the install as unpackaged and stands down.

An AppImage from a prerelease also follows `latest`, so a manager offers it the last full release,
which is older.

The release gains one asset, `preman-desktop-<version>-<target>.AppImage.zsync`, and the Linux
runner needs the `zsync` package. An arm64 AppImage, when there is one, gets its own `.zsync` with
no change: the pattern carries the target.
