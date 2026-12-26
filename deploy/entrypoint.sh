#!/bin/sh
# Writes the hub's first settings into an empty /data, then runs rigd.
set -eu
umask 077
config="$RIG_HOME/config.toml"
if [ "${1:-}" = rigd ] && [ ! -e "$config" ]; then
    mkdir -p "$RIG_HOME"
    if [ -n "${RIG_PUBLIC_URL:-}" ]; then
        rig hub config --container --url "$RIG_PUBLIC_URL" >"$config.new"
    else
        rig hub config --container >"$config.new"
    fi
    mv "$config.new" "$config"
fi
exec "$@"
