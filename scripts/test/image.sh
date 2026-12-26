#!/usr/bin/env bash
# Tests a built image with throwaway containers and volumes.
#
#   scripts/test/image.sh [image]
set -euo pipefail

image=${1:-open-bitrig}
name="rig-image-test-$$"
root=$(cd "$(dirname "$0")/../.." && pwd)
tmp=$(mktemp -d)
cleanup() {
    docker rm -f "$name" >/dev/null 2>&1 || true
    docker volume rm "$name" "$name-new" "$name-bare" >/dev/null 2>&1 || true
    rm -rf "$tmp"
}
trap cleanup EXIT
fail() {
    echo "FAILED: $*" >&2
    docker logs "$name" >&2 || true
    exit 1
}
start() {
    docker run -d --name "$name" --cap-drop ALL --security-opt no-new-privileges \
        -e RIG_PUBLIC_URL="${2-https://rig.example.com}" -v "$1:/data" "$image" >/dev/null
    for _ in $(seq 90); do
        state=$(docker inspect -f '{{.State.Health.Status}}' "$name")
        [ "$state" != healthy ] || return 0
        sleep 1
    done
    fail "it is $state, not healthy"
}

start "$name"
docker exec "$name" rig status
[ "$(docker exec "$name" id -un)" = rig ] || fail "it does not run as rig"
docker exec "$name" git --version
docker exec "$name" grep -q 'public_url = "https://rig.example.com"' /data/.rig/config.toml ||
    fail "the address is not in its settings"
docker exec "$name" sh -c 'curl -fsS http://127.0.0.1:7420/' | grep -qi '<div id="root"' ||
    fail "the web UI is not built in"

# A backup from the running container goes into another volume.
docker exec "$name" rig backup -o - >"$tmp/backup.tar.zst"
token=$(docker exec "$name" cat /data/.rig/local-token)
docker run --rm -i -v "$name-new:/data" "$image" rig restore - <"$tmp/backup.tar.zst"
time docker stop "$name" >/dev/null
[ "$(docker inspect -f '{{.State.ExitCode}}' "$name")" = 0 ] || fail "it did not stop cleanly"
docker rm "$name" >/dev/null
start "$name-new"
[ "$(docker exec "$name" cat /data/.rig/local-token)" = "$token" ] || fail "not what was backed up"

# Without a domain it starts too, and offers no link that works nowhere.
docker rm -f "$name" >/dev/null
start "$name-bare" ""
docker exec "$name" rig org create Acme --owner Ana | grep -q 'no link for a browser' ||
    fail "it offers a link without having a domain"

# The compose example: valid, with only the two ports.
ports=$(RIG_DOMAIN=rig.example.com docker compose -f "$root/deploy/docker-compose.yml" config |
    sed -n 's/^ *published: "\(.*\)"/\1/p' | sort | tr '\n' ' ')
[ "$ports" = "443 7421 " ] || fail "the example publishes: $ports"
docker run --rm -e RIG_DOMAIN=rig.example.com -v "$root/deploy/Caddyfile:/etc/caddy/Caddyfile:ro" \
    caddy:2 caddy validate --config /etc/caddy/Caddyfile
echo "image: ok"
