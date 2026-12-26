#!/usr/bin/env bash
# Tests scripts/install.sh with made-up releases in a temporary folder: no
# network, nothing outside that folder. Needs xz.
set -euo pipefail

script="$(cd "$(dirname "$0")/.." && pwd)/install.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp/home"
mkdir "$HOME"

case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) target=aarch64-apple-darwin ;;
    Darwin-x86_64) target=x86_64-apple-darwin ;;
    Linux-aarch64) target=aarch64-unknown-linux-gnu ;;
    *) target=x86_64-unknown-linux-gnu ;;
esac

fail() {
    echo "FAILED: $*" >&2
    [ ! -f "$tmp/out" ] || cat "$tmp/out" >&2
    exit 1
}
sum() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi; }

# release <folder> <rig's version> <rigd's version>
release() {
    mkdir -p "$1"
    local pair program package version
    for pair in "rig rig-cli $2" "rigd rigd $3"; do
        read -r program package version <<<"$pair"
        mkdir -p "$tmp/pack/$package-$target"
        printf '#!/bin/sh\necho "%s %s"\n' "$program" "$version" >"$tmp/pack/$package-$target/$program"
        chmod 755 "$tmp/pack/$package-$target/$program"
        tar -cf - -C "$tmp/pack" "$package-$target" | xz >"$1/$package-$target.tar.xz"
        (cd "$1" && sum "$package-$target.tar.xz" >"$package-$target.tar.xz.sha256")
    done
}
install() { env PATH="${path:-$PATH}" sh "$script" "$@" >"$tmp/out" 2>&1; }
said() { grep -qF -- "$1" "$tmp/out" || fail "it did not say: $1"; }
installed() {
    [ "$("$dir/rigd" --version) $("$dir/rig" --version)" = "rigd $1 rig $1" ] || fail "$1 is not in $dir"
    [ "$(find "$dir" -name '.*.new' | wc -l)" -eq 0 ] || fail "something was left in $dir"
}

release "$tmp/one" 0.1.0 0.1.0
release "$tmp/two" 0.2.0-rc.1 0.2.0-rc.1
dir="$tmp/with a space/bin"

install --from "$tmp/one" --dir "$dir" || fail "a first install"
said "Installed rig and rigd 0.1.0"
said "is not in your PATH"
installed 0.1.0

install --from "$tmp/one" --dir "$dir" || fail "the same again"
said "were already in"

# Without --dir it finds the installed one.
path="$dir:$PATH" install --from "$tmp/two" || fail "an upgrade"
said "Upgraded rig and rigd from 0.1.0 to 0.2.0-rc.1"
installed 0.2.0-rc.1

! install --from "$tmp/one" --dir "$dir" --version 0.3.0 || fail "it took another version than asked for"
said "the archives hold 0.1.0"

release "$tmp/mixed" 0.4.0 0.5.0
! install --from "$tmp/mixed" --dir "$dir" || fail "it took two versions"
said "nothing was changed"

release "$tmp/changed" 0.6.0 0.6.0
printf x >>"$tmp/changed/rig-cli-$target.tar.xz"
! install --from "$tmp/changed" --dir "$dir" || fail "it took a changed archive"
said "does not match its checksum"

rm "$tmp/one/rigd-$target.tar.xz.sha256"
! install --from "$tmp/one" --dir "$dir" || fail "it took an unchecked archive"
installed 0.2.0-rc.1

mkdir "$tmp/r"
printf '#!/bin/sh\necho "RIG -- The R Installation Manager"\n' >"$tmp/r/rig"
chmod 755 "$tmp/r/rig"
! install --from "$tmp/two" --dir "$tmp/r" || fail "it replaced another rig"
said "is another program"

# Cut short at any line, as a broken download, it must do nothing.
lines=$(wc -l <"$script")
for cut in 40 $((lines / 2)) $((lines - 1)); do
    head -n "$cut" "$script" >"$tmp/cut.sh"
    sh "$tmp/cut.sh" --from "$tmp/two" --dir "$tmp/cut" >"$tmp/out" 2>&1 || true
    [ ! -e "$tmp/cut" ] || fail "cut at line $cut it still installed"
done

# The release list, as GitHub sends it.
cat >"$tmp/releases.json" <<'JSON'
[
  {
    "tag_name": "v0.3.0",
    "draft": true,
    "prerelease": false,
    "body": "a draft"
  },
  {
    "tag_name": "v0.2.0-rc.1",
    "draft": false,
    "prerelease": true,
    "body": "\"tag_name\": \"v9.9.9\", \"prerelease\": false"
  },
  {
    "tag_name": "v0.1.0",
    "draft": false,
    "prerelease": false
  }
]
JSON
sed '$d' "$script" >"$tmp/functions.sh"
# shellcheck disable=SC1091 # made above
list=$(. "$tmp/functions.sh" && list_releases "$tmp/releases.json")
[ "$list" = $'v0.2.0-rc.1 true\nv0.1.0 false' ] || fail "the release list: $list"

echo "install.sh: ok"
