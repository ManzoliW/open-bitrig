#!/bin/sh
# Installs rig and rigd on macOS and Linux, or upgrades them.
#
#   curl -fsSL https://raw.githubusercontent.com/ManzoliW/open-bitrig/main/scripts/install.sh | sh
#   curl -fsSL .../install.sh | sh -s -- --pre
#
# It downloads both programs from one GitHub release, checks their SHA-256
# sums, tries them, and only then replaces the installed ones. It changes
# nothing else: no shell profile, no service. `rig hub upgrade` runs this
# same script (it is built into rig).

set -eu

REPO="ManzoliW/open-bitrig"

usage() {
    cat <<'USAGE'
Installs rig and rigd, or upgrades them. Run it again at any time.

  --version <v>   This version, such as 0.1.0-rc.5
  --pre           The newest release, pre-releases included
                  [default: the newest stable release; while there is none,
                  the newest pre-release]
  --dir <folder>  Where to put them [default: where they are already; else
                  /usr/local/bin for root on Linux, and ~/.local/bin]
  --from <folder> Take the archives and their .sha256 files from this folder
                  instead of GitHub (a computer without internet)
  --help          This text

The same as variables: RIG_VERSION, RIG_PRE=1, RIG_INSTALL_DIR, RIG_FROM.
USAGE
}

say() { printf '%s\n' "$*"; }
fail() {
    printf 'error: %s\n' "$*" >&2
    exit 1
}
has() { command -v "$1" >/dev/null 2>&1; }

# download <url> <file>
download() {
    if has curl; then
        curl --proto '=https' --tlsv1.2 -fsSL --retry 3 -o "$2" "$1"
    elif has wget; then
        wget -q --https-only -O "$2" "$1"
    else
        fail "this needs curl or wget"
    fi
}

# The release archives' name for this computer.
find_target() {
    os=$(uname -s)
    arch=$(uname -m)
    case "$os" in
        Darwin)
            # A shell under Rosetta calls an Apple silicon Mac x86_64.
            if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ]; then
                arch=arm64
            fi
            suffix=apple-darwin
            ;;
        Linux) suffix=unknown-linux-gnu ;;
        *) fail "there are no programs for $os here; on Windows use install.ps1" ;;
    esac
    case "$arch" in
        x86_64 | amd64) target="x86_64-$suffix" ;;
        arm64 | aarch64) target="aarch64-$suffix" ;;
        *) fail "there are no programs for $arch; build from source (README.md)" ;;
    esac
}

# Reads GitHub's release list; prints `<tag> <prerelease>`, newest first.
# Release notes hold any text, but quotes in them are escaped, so a line that
# starts with a plain "tag_name" is the real one.
list_releases() {
    awk '
        /^[[:space:]]*"tag_name":/ { split($0, part, "\""); tag = part[4] }
        /^[[:space:]]*"draft": true/ { tag = "" }
        /^[[:space:]]*"prerelease":/ {
            if (tag != "") print tag, ($0 ~ /true/ ? "true" : "false")
            tag = ""
        }
    ' "$1"
}

pick_version() {
    releases="$tmp/releases.json"
    download "https://api.github.com/repos/$REPO/releases?per_page=50" "$releases" ||
        fail "cannot read the release list (GitHub limits how often); name one with --version"
    list_releases "$releases" >"$tmp/releases"
    if [ "$pre" = 0 ]; then
        version=$(awk '$2 == "false" { print $1; exit }' "$tmp/releases")
        if [ -z "$version" ]; then
            say "There is no stable release yet; taking the newest pre-release."
        fi
    fi
    if [ -z "$version" ]; then
        version=$(awk 'NR == 1 { print $1 }' "$tmp/releases")
    fi
    [ -n "$version" ] || fail "found no release of $REPO"
}

sha256() {
    if has sha256sum; then
        sha256sum "$1" | cut -d ' ' -f 1
    elif has shasum; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    elif has openssl; then
        openssl dgst -sha256 "$1" | sed 's/^.* //'
    else
        fail "this needs sha256sum, shasum or openssl to check the download"
    fi
}

# Fetches, checks and unpacks one package; its files end up in $tmp/new.
fetch() {
    archive="$1-$target.tar.xz"
    if [ -n "$from" ]; then
        [ -f "$from/$archive" ] || fail "$from/$archive is missing"
        [ -f "$from/$archive.sha256" ] || fail "$from/$archive.sha256 is missing"
        cp "$from/$archive" "$from/$archive.sha256" "$tmp/"
    else
        url="https://github.com/$REPO/releases/download/$version/$archive"
        say "Downloading $archive"
        download "$url" "$tmp/$archive" ||
            fail "cannot download $url; does release $version exist?"
        download "$url.sha256" "$tmp/$archive.sha256" ||
            fail "cannot download $url.sha256, so $archive cannot be checked"
    fi
    want=$(awk 'NR == 1 { print tolower($1) }' "$tmp/$archive.sha256")
    got=$(sha256 "$tmp/$archive")
    [ "${#want}" = 64 ] || fail "$archive.sha256 holds no SHA-256 sum"
    [ "$want" = "$got" ] ||
        fail "$archive does not match its checksum; nothing was installed
  expected $want
  got      $got"
    # Not `tar -J`: some tars cannot, and this names what is missing.
    if has xz; then
        xz -dc "$tmp/$archive" >"$tmp/archive.tar"
        tar -xf "$tmp/archive.tar" -C "$tmp/new" --strip-components 1
    elif [ "$(uname -s)" = Darwin ]; then
        tar -xf "$tmp/$archive" -C "$tmp/new" --strip-components 1
    else
        fail "this needs xz to unpack: apt install xz-utils, or dnf install xz"
    fi
}

# Whether the rig in folder $1 is this one: R's installation manager and a
# Debian package have a program called rig too.
ours() {
    [ -x "$1/rig" ] && [ -x "$1/rigd" ] &&
        "$1/rigd" --version 2>/dev/null | grep -q '^rigd [0-9]'
}

pick_dir() {
    old_ifs=$IFS
    IFS=:
    # shellcheck disable=SC2086 # split at the colons
    set -f -- ${PATH:-} "${CARGO_HOME:-$HOME/.cargo}/bin" "$HOME/.local/bin"
    IFS=$old_ifs
    set +f
    for candidate in "$@"; do
        case "$candidate" in
            /*) ;;
            *) continue ;;
        esac
        # A link belongs to a package manager, and another user's folder to them.
        if [ -w "$candidate" ] && [ ! -L "$candidate/rig" ] && ours "$candidate"; then
            dir=$candidate
            return
        fi
    done
    if [ "$(uname -s)" = Linux ] && [ "$(id -u)" = 0 ]; then
        dir=/usr/local/bin
    else
        dir="$HOME/.local/bin"
    fi
}

main() {
    version=${RIG_VERSION:-}
    pre=${RIG_PRE:-0}
    dir=${RIG_INSTALL_DIR:-}
    from=${RIG_FROM:-}
    while [ $# -gt 0 ]; do
        case "$1" in
            --version | --dir | --from)
                [ $# -ge 2 ] && [ -n "$2" ] || fail "$1 needs a value"
                case "$1" in
                    --version) version=$2 ;;
                    --dir) dir=$2 ;;
                    --from) from=$2 ;;
                esac
                shift 2
                ;;
            --pre)
                pre=1
                shift
                ;;
            -h | --help)
                usage
                exit 0
                ;;
            *) fail "unknown option $1; see --help" ;;
        esac
    done

    find_target
    # Next to nothing is written before the programs are known to be good.
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/rig-install.XXXXXX")
    staged=
    trap 'rm -rf "$tmp"; [ -z "$staged" ] || rm -f "$staged/.rig.new" "$staged/.rigd.new"' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM HUP
    mkdir "$tmp/new"

    if [ -z "$from" ]; then
        [ -n "$version" ] || pick_version
        case "$version" in
            v*) ;;
            *) version="v$version" ;;
        esac
    fi
    [ -n "$dir" ] || pick_dir
    case "$dir" in
        /*) ;;
        *) dir="$PWD/$dir" ;;
    esac
    if [ -e "$dir/rig" ] && ! ours "$dir"; then
        fail "$dir/rig is another program (or its rigd is missing); choose a folder with --dir"
    fi

    fetch rigd
    fetch rig-cli
    for program in rig rigd; do
        [ -f "$tmp/new/$program" ] || fail "the release holds no $program"
        chmod 755 "$tmp/new/$program"
    done

    mkdir -p "$dir" 2>/dev/null || true
    [ -d "$dir" ] && [ -w "$dir" ] ||
        fail "cannot write to $dir; run this with sudo, or choose a folder with --dir"
    before=
    if ours "$dir"; then
        before=$("$dir/rigd" --version)
        before=${before#rigd }
    fi
    # Tried where they will be: /tmp may forbid running programs.
    staged=$dir
    for program in rig rigd; do
        rm -f "$dir/.$program.new"
        cp "$tmp/new/$program" "$dir/.$program.new"
    done
    now=$("$dir/.rigd.new" --version 2>"$tmp/why") || {
        cat "$tmp/why" >&2
        fail "this rigd does not run here, so nothing was changed. On Linux it needs glibc 2.35 or \
newer (Ubuntu 22.04, Debian 12); else build from source (README.md) or use Docker (docs/SELF-HOSTING.md)"
    }
    now=${now#rigd }
    cli=$("$dir/.rig.new" --version) || fail "this rig does not run here; nothing was changed"
    [ "${cli#rig }" = "$now" ] ||
        fail "rig is ${cli#rig } but rigd is $now; nothing was changed"
    if [ -n "$version" ] && [ "${version#v}" != "$now" ]; then
        fail "asked for ${version#v}, but the archives hold $now; nothing was changed"
    fi

    # Renaming works while the old ones run.
    mv -f "$dir/.rigd.new" "$dir/rigd"
    mv -f "$dir/.rig.new" "$dir/rig"
    staged=

    if [ -z "$before" ]; then
        say "Installed rig and rigd $now in $dir"
    elif [ "$before" = "$now" ]; then
        say "rig and rigd $now were already in $dir; installed them again"
    else
        say "Upgraded rig and rigd from $before to $now in $dir"
    fi

    # `rig hub upgrade` says what comes next itself.
    [ -z "${RIG_NO_HINTS:-}" ] || return 0
    found=$(command -v rig 2>/dev/null || true)
    case ":${PATH:-}:" in
        *":$dir:"*)
            if [ -n "$found" ] && [ "$found" != "$dir/rig" ]; then
                say "Careful: \`rig\` runs $found, which comes first in your PATH."
            fi
            ;;
        *)
            say "$dir is not in your PATH. Add this line to your shell's profile"
            say "(~/.zshrc on macOS, ~/.profile or ~/.bashrc on Linux) and open a new terminal:"
            say "  export PATH=\"$dir:\$PATH\""
            ;;
    esac
    if [ -n "$before" ]; then
        say "A rigd that is running stays the old one until it restarts, which stops its agents:"
        if [ -e /etc/systemd/system/rig-hub.service ]; then
            say "  sudo rig hub install && sudo systemctl restart rig-hub"
        else
            say "  rig service restart   (if you used \`rig service install\`)"
        fi
    elif [ "$(uname -s)" = Linux ] && [ "$(id -u)" = 0 ]; then
        say "Next, to make this server a hub: rig hub install   (docs/SELF-HOSTING.md)"
    else
        say "Next: rig service install   (starts rigd now and at every login)"
    fi
}

# Last, so a download cut short runs nothing.
main "$@"
