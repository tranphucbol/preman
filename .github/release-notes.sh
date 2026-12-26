#!/usr/bin/env bash
# The release body, printed to stdout: the highlights, how to install, what changed grouped by
# kind, and the compare link.
#
# The highlights are the tag's message. Everything after its first line, the version, is copied as
# written, so a release that deserves a summary is tagged with one:
#
#   git tag -a v0.27.0 -F notes.txt    # notes.txt: "v0.27.0", a blank line, then "- **...**" bullets
#
# A tag whose message is the version alone gets no Highlights section. Nothing can write that
# summary from commit titles; a reader wants what changed for them, not which branches merged.
#
# `gh release create --generate-notes` is deliberately not used. It lists a pull request only when
# that pull request's *merge commit* is in the tagged range, which makes it silently empty for two
# things this repository does: tagging a commit whose history holds the branch commits rather than
# the merge (v0.2.0 shipped with no changelog for exactly this reason), and pushing straight to
# main, which no generator attributes to a pull request because there isn't one. Walking the
# commits and asking GitHub which pull request contains each one answers both, and a direct commit
# still gets a line instead of vanishing. The grouping `--generate-notes` does with labels is done
# here from the conventional prefix every pull request title carries.
#
# Usage: release-notes.sh <tag> [owner/repo]. Needs `gh` authenticated and the full git history.
set -euo pipefail

tag=${1:?usage: release-notes.sh <tag> [owner/repo]}
repo=${2:-$(gh repo view --json nameWithOwner --jq .nameWithOwner)}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

# `feat(scope)!: subject` -> kind `feat`, subject `subject`.
conventional_title='^([a-z]+)(\([^)]*\))?!?:[[:space:]]*(.+)$'
pgp_signature='-----BEGIN PGP SIGNATURE-----'

# The tag before this one, prereleases included, because that is the boundary a reader compares
# against: `v0.1.0`'s changelog starts where `v0.1.0-rc.1` ended.
previous=$(git describe --tags --abbrev=0 --match 'v*' "$tag^" 2>/dev/null || true)
range=$tag
[ -n "$previous" ] && range="$previous..$tag"

# The local tag is read first; the API is asked when the checkout holds the tag as a plain ref to
# the commit, which loses the message.
highlights=""
if [ "$(git cat-file -t "$tag" 2>/dev/null || true)" = tag ]; then
  highlights=$(git tag -l --format='%(contents:body)' "$tag")
else
  object=$(gh api "repos/$repo/git/ref/tags/$tag" --jq 'select(.object.type == "tag") | .object.sha' 2>/dev/null || true)
  if [ -n "$object" ]; then
    highlights=$(gh api "repos/$repo/git/tags/$object" --jq .message | sed '1,/^$/d' | sed "/^$pgp_signature/,\$d")
  fi
fi

features=""
fixes=""
maintenance=""
other=""

# One changelog line, filed under the section its title's prefix names. The prefix is dropped and
# the subject capitalised, because under "### Fixes" a leading "fix:" says nothing twice.
add_entry() {
  local title=$1 suffix=$2 kind="" subject=$1
  if [[ $title =~ $conventional_title ]]; then
    kind=${BASH_REMATCH[1]}
    subject=${BASH_REMATCH[3]}
    subject="$(printf '%s' "${subject:0:1}" | tr '[:lower:]' '[:upper:]')${subject:1}"
  fi
  local line="* $subject $suffix"$'\n'
  case $kind in
    feat | perf) features+=$line ;;
    fix | revert) fixes+=$line ;;
    docs | chore | test | ci | build | refactor | style) maintenance+=$line ;;
    *) other+="* $title $suffix"$'\n' ;;
  esac
}

entries=0
seen=""
# Merges are skipped: the pull request they close is already one entry, and "Merge pull request #8"
# is not a description of anything.
while read -r sha; do
  [ -n "$sha" ] || continue
  pull=$(gh api "repos/$repo/commits/$sha/pulls" --jq '.[0] // empty | "\(.number)\t\(.title)\t\(.user.login)"' 2>/dev/null || true)

  if [ -n "$pull" ]; then
    number=${pull%%$'\t'*}
    without_number=${pull#*$'\t'}
    title=${without_number%%$'\t'*}
    login=${without_number##*$'\t'}
    # Several commits of one branch resolve to one pull request; the reader wants it once.
    case " $seen " in *" $number "*) continue ;; esac
    seen="$seen $number"
    add_entry "$title" "by @$login in https://github.com/$repo/pull/$number"
  else
    login=$(gh api "repos/$repo/commits/$sha" --jq '.author.login // empty' 2>/dev/null || true)
    subject=$(git log -1 --format=%s "$sha")
    if [ -n "$login" ]; then
      add_entry "$subject" "by @$login in https://github.com/$repo/commit/$sha"
    else
      add_entry "$subject" "in https://github.com/$repo/commit/$sha"
    fi
  fi
  entries=$((entries + 1))
done <<EOF
$(git rev-list --reverse --no-merges "$range")
EOF

# A release whose changelog would be empty is a wrong tag, not a quiet release: the artifacts are
# about to be built from a commit that adds nothing to the last one.
if [ "$entries" -eq 0 ]; then
  echo "::error::no commits between ${previous:-the start of history} and $tag" >&2
  exit 1
fi

# The install table links each file directly, because "take it from Assets" sends a reader through
# some twenty-five files, manifests and signatures included, to find the one that fits. The file names
# carry the version without the `v` (the workflow's `version` output), and the tag is what the
# download URL is under, release candidates included. A placeholder this script does not know is
# a typo in the install file, and a link to `@vesion@` on a published page is worse than a failed
# release, so it stops here, before anything is created.
version=${tag#v}
download="https://github.com/$repo/releases/download/$tag"
install=$(cat "$here/release-notes-install.md")
install=${install//@version@/$version}
install=${install//@download@/$download}
placeholder='@[a-z]+@'
if [[ $install =~ $placeholder ]]; then
  echo "::error::release-notes-install.md still holds ${BASH_REMATCH[0]} after the version and download are filled in; the script knows @version@ and @download@" >&2
  exit 1
fi

if [ -n "$highlights" ]; then
  printf '## Highlights\n\n%s\n\n' "$highlights"
fi
printf '%s\n' "$install"
printf '\n## What'\''s Changed\n'
[ -z "$features" ] || printf '### Features\n%s' "$features"
[ -z "$fixes" ] || printf '### Fixes\n%s' "$fixes"
[ -z "$maintenance" ] || printf '### Maintenance\n%s' "$maintenance"
[ -z "$other" ] || printf '### Other Changes\n%s' "$other"

if [ -n "$previous" ]; then
  printf '\n**Full Changelog**: https://github.com/%s/compare/%s...%s\n' "$repo" "$previous" "$tag"
else
  printf '\n**Full Changelog**: https://github.com/%s/commits/%s\n' "$repo" "$tag"
fi
