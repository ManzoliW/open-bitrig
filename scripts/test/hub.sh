#!/usr/bin/env bash
# Runs `rig hub` for real: it makes a user, a system service and folders, and
# deletes them. Only for a throwaway machine with systemd; run as root.
#
#   RIG_TEST_THROWAWAY=1 scripts/test/hub.sh <folder with rig and rigd>
set -euo pipefail

[ "${RIG_TEST_THROWAWAY:-}" = 1 ] || {
    echo "this changes the system; set RIG_TEST_THROWAWAY=1 on a throwaway machine" >&2
    exit 2
}
programs=$(cd "$1" && pwd)
tmp=$(mktemp -d)
data=/var/lib/rig

fail() {
    echo "FAILED: $*" >&2
    journalctl -u rig-hub -n 30 --no-pager >&2 || true
    exit 1
}
step() { echo "--- $*"; }
pid() { systemctl show --property=MainPID --value rig-hub; }
hub() { /usr/local/bin/rig hub "$@"; }

step "install"
"$programs/rig" hub install --url https://rig.example.com | tee "$tmp/out"
grep -q "It is running (port 7420" "$tmp/out" || fail "it does not say that it runs"
systemctl is-active --quiet rig-hub || fail "not running"
systemctl is-enabled --quiet rig-hub || fail "not at boot"
systemd-analyze verify /etc/systemd/system/rig-hub.service || fail "systemd does not like the unit"
[ "$(stat -c %U "/proc/$(pid)")" = rig ] || fail "rigd does not run as rig"
[ "$(stat -c '%U %a' $data)" = "rig 700" ] || fail "$data is not private"
[ "$(stat -c '%U %a' $data/.rig/config.toml)" = "rig 600" ] || fail "the config is not private"
hub exec status | grep -q "is running on" || fail "rig cannot reach it"
hub status

step "the sandbox"
systemd-analyze security --no-pager rig-hub | tail -n 1
grep -q '^CapEff:[[:space:]]*0*$' "/proc/$(pid)/status" || fail "rigd has capabilities"
grep -q '^NoNewPrivs:[[:space:]]*1$' "/proc/$(pid)/status" || fail "rigd can gain privileges"

step "an agent, as a member would start one"
runuser -u rig -- sh -c "cd $data && git init -q demo && cd demo && git -c user.name=a -c user.email=a@example.com commit -q --allow-empty -m first"
cat >"$tmp/agent.sh" <<'AGENT'
id -un >agent.out
touch /etc/evil /usr/local/bin/evil 2>/dev/null && echo "wrote outside" >>agent.out
ls /root >/dev/null 2>&1 && echo "saw root" >>agent.out
[ -t 0 ] && echo "has a terminal" >>agent.out
mv agent.out /var/lib/rig/agent.out
sleep 1000
AGENT
install -o rig -m 0600 "$tmp/agent.sh" $data/agent.sh
hub exec agent new --repo $data/demo --cmd bash -- $data/agent.sh
for _ in $(seq 60); do [ ! -e $data/agent.out ] || break; sleep 1; done
[ "$(cat $data/agent.out)" = $'rig\nhas a terminal' ] || fail "the agent: $(cat $data/agent.out)"

step "install again changes and restarts nothing"
before=$(pid)
hub install | tee "$tmp/out"
grep -q "nothing changed" "$tmp/out" || fail "it changed something"
[ "$(pid)" = "$before" ] || fail "it restarted the hub"

step "backup while it runs, then restore"
hub backup "$tmp/hub.tar.zst"
[ "$(stat -c '%U %a' "$tmp/hub.tar.zst")" = "root 600" ] || fail "the backup is not private"
token=$(cat $data/.rig/local-token)
runuser -u rig -- sh -c "echo later > $data/.rig/later.toml"
hub restore "$tmp/hub.tar.zst"
[ "$(cat $data/.rig/local-token)" = "$token" ] || fail "another token"
[ ! -e $data/.rig/later.toml ] || fail "a later file is still there"
ls $data/.rig/before-restore-*/later.toml || fail "the later file is lost"
hub exec status >/dev/null || fail "it does not run after the restore"
! hub restore /etc/hostname || fail "it restored something that is no backup"
systemctl is-active --quiet rig-hub || fail "it does not run after a refused restore"

step "a restart after a crash"
systemctl kill --signal=KILL rig-hub
for _ in $(seq 60); do ! systemctl is-active --quiet rig-hub || break; sleep 1; done
sleep 1
systemctl is-active --quiet rig-hub || fail "it did not come back"

step "upgrade from a folder"
version=$(/usr/local/bin/rigd --version)
target="$(uname -m)-unknown-linux-gnu"
mkdir "$tmp/release"
for pair in "rig rig-cli" "rigd rigd"; do
    read -r program package <<<"$pair"
    install -D "$programs/$program" "$tmp/pack/$package-$target/$program"
    tar -cJf "$tmp/release/$package-$target.tar.xz" -C "$tmp/pack" "$package-$target"
    (cd "$tmp/release" && sha256sum "$package-$target.tar.xz" >"$package-$target.tar.xz.sha256")
done
before=$(pid)
hub upgrade --from "$tmp/release" | tee "$tmp/out"
grep -q "it goes on" "$tmp/out" || fail "the same version is no upgrade"
[ "$(pid)" = "$before" ] || fail "it restarted for nothing"
# The program was replaced, so now the running one is an old one.
hub status | grep -q "was replaced" || fail "it does not notice the old program"
hub upgrade --from "$tmp/release" | tee "$tmp/out"
grep -q "The hub went from ${version#rigd }" "$tmp/out" || fail "no upgrade"
[ "$(pid)" != "$before" ] || fail "it did not restart"
[ "$(find /var/backups/rig -name 'rig-backup-*.tar.zst' | wc -l)" -ge 1 ] || fail "no backup before the upgrade"

step "uninstall keeps the data"
hub uninstall
[ ! -e /etc/systemd/system/rig-hub.service ] || fail "the unit is still there"
! pgrep -x rigd || fail "rigd still runs"
[ "$(cat $data/.rig/local-token)" = "$token" ] || fail "the data is gone"
hub install >/dev/null
hub exec status >/dev/null || fail "it does not go on with its data"

step "clean up"
hub uninstall >/dev/null
userdel rig
rm -rf $data /var/backups/rig /usr/local/bin/rig /usr/local/bin/rigd "$tmp"
echo "rig hub: ok"
