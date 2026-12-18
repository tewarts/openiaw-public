#!/usr/bin/env bash
# Builds the public copy of OpenIAW from this repository's last commit, in a new folder with a fresh git history
# of one commit. The design kit is a private submodule here; the public copy carries only the parts OpenIAW uses:
# the generated Slint theme, the IBM Plex fonts with their licence, and the two symbols the program draws.
#
# Usage (Git Bash, from anywhere in this repository):
#   rust/scripts/export_public.sh <new empty folder> "<author name>" "<author email>"
#   rust/scripts/export_public.sh <existing public checkout> "<author name>" "<author email>" "<commit message>"
# The second form replaces every tracked file of the public checkout with this export and commits the difference
# as one commit on top of its history; files git ignores there (a release/ folder) are left alone.
set -euo pipefail
out=${1:?give an empty folder for the public copy}
name=${2:?give the author name}
email=${3:?give the author email, for example the GitHub noreply address}
message=${4:-}
root=$(git rev-parse --show-toplevel)
update=""
if [ -d "$out/.git" ]; then
    [ -n "$message" ] || { echo "give a commit message to update $out" >&2; exit 1; }
    [ -z "$(git -C "$out" status --porcelain)" ] || { echo "$out has uncommitted changes" >&2; exit 1; }
    update=$out
    out=$(mktemp -d)
elif [ -e "$out" ] && [ -n "$(ls -A "$out")" ]; then
    echo "$out is not empty" >&2
    exit 1
fi
mkdir -p "$out"
git -C "$root" archive HEAD | tar -x -C "$out"
rm -f "$out/.gitmodules"
rm -rf "$out/design"
mkdir -p "$out/design/build" "$out/design/fonts" "$out/design/icons"
cp "$root/design/build/theme-tokens.slint" "$out/design/build/"
cp "$root/design/fonts/"*.ttf "$root/design/fonts/OFL.txt" "$out/design/fonts/"
cp "$root/design/icons/lock.svg" "$root/design/icons/danger.svg" "$out/design/icons/"
cat > "$out/design/README.md" <<'TXT'
# Design kit (the parts OpenIAW uses)

- `build/theme-tokens.slint`: colours, fonts and sizes, generated from the workshop design kit.
- `fonts/`: IBM Plex Sans, Sans Condensed and Mono, unmodified, from github.com/IBM/plex. They are under the SIL
  Open Font License 1.1 (`fonts/OFL.txt`), not the GPL.
- `icons/`: the lock and danger symbols.
TXT
if [ -n "$update" ]; then
    git -C "$update" ls-files -z | (cd "$update" && xargs -0 rm -f)
    cp -R "$out"/. "$update"/
    rm -rf "$out"
    git -C "$update" add -A
    git -C "$update" -c user.name="$name" -c user.email="$email" commit -q -m "$message"
    git -C "$update" log --format='%h %an <%ae> %s' -1
    exit 0
fi
git -C "$out" init -q -b main
git -C "$out" add -A
git -C "$out" -c user.name="$name" -c user.email="$email" commit -q -m "OpenIAW $(grep -m1 '^version' "$root/rust/Cargo.toml" | cut -d'"' -f2)"
git -C "$out" log --format='%h %an <%ae> %s'
