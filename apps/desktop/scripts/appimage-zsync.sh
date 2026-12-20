#!/usr/bin/env bash
# Writes the .zsync an AppImage updater reads beside a staged AppImage, after checking what the
# AppImage says about itself (record 135):
#
#   appimage-zsync.sh <appimage> <version>
#
#   <appimage>  the AppImage under the name the release publishes it as; `<appimage>.zsync` is
#               written beside it
#   <version>   what its desktop entry must give as X-AppImage-Version
#
# linuxdeploy's appimagetool embeds the update information and writes a .zsync of its own, but for
# the name Tauri gave the file, and the release renames it. A .zsync names the file it describes,
# so this one is made again from the renamed file. Before that, the embedded information must be
# `gh-releases-zsync` on the latest release with a pattern that matches the .zsync written here,
# or an AppImage manager would look for a file the release does not have.
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "usage: appimage-zsync.sh <appimage> <version>" >&2
  exit 1
fi
appimage="$1"
version="$2"
name="$(basename "$appimage")"

fail() {
  echo "appimage-zsync.sh: $*" >&2
  exit 1
}

[ -f "$appimage" ] || fail "no AppImage at $appimage"
command -v zsyncmake >/dev/null || fail "zsyncmake is missing; it comes with the zsync package"

# The runtime answers these before it mounts anything, so they need no FUSE. With
# APPIMAGE_EXTRACT_AND_RUN set (the release job sets it), the runtime skips its own options and
# starts the app with them, so it is unset here.
runtime() { env -u APPIMAGE_EXTRACT_AND_RUN "$@"; }
info="$(runtime "$appimage" --appimage-updateinformation)"
IFS='|' read -r transport owner repo release pattern extra <<<"$info"
[ "$transport" = gh-releases-zsync ] || fail "update information is '$info', not gh-releases-zsync"
[ -n "$owner" ] && [ -n "$repo" ] || fail "update information '$info' names no repository"
[ "$release" = latest ] || fail "update information '$info' does not follow the latest release"
[ -z "$extra" ] || fail "update information '$info' has more than five fields"
# shellcheck disable=SC2053 # deliberate: the pattern is a glob, as the updater reads it
[[ "$name.zsync" == $pattern ]] || fail "'$name.zsync' does not match the embedded '$pattern'"

# The desktop entry at the root of the AppImage is the one an AppImage manager reads.
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
appimage_path="$(cd "$(dirname "$appimage")" && pwd)/$name"
(cd "$work" && runtime "$appimage_path" --appimage-extract '*.desktop' >/dev/null)
entries=("$work"/squashfs-root/*.desktop)
[ -f "${entries[0]}" ] || fail "no desktop entry at the root of $name"
grep -qx "X-AppImage-Version=$version" "${entries[@]}" ||
  fail "the desktop entry does not give X-AppImage-Version=$version: $(grep -h '^X-AppImage' "${entries[@]}" || true)"

rm -f "$appimage.zsync"
zsyncmake -u "$name" -o "$appimage.zsync" "$appimage"
echo "$name: $info"
# The header, up to the blank line the block checksums follow.
sed '/^$/q' "$appimage.zsync"
