#!/bin/sh
# Exercise the managed probe against an isolated real Rex server.
set -eu
cd "$(dirname "$0")/.."
umask 077
test "$(id -u)" != 0
tmp=$(mktemp -d /tmp/rbox.XXXXXXXX)
name=$(basename "$tmp")
cleanup() {
    if test -f "$tmp/pid"; then kill "$(cat "$tmp/pid")" 2>/dev/null || true; fi
    rm -rf "$tmp"
}
trap cleanup EXIT
# Reuse the signed local binary, skipping the Linux-only transfer step.
ln -s "$(command -v rex)" "$tmp/rex"
sed '/^if \[ "\$phase" = start \]; then$/,/^fi$/ { /mkdir -m 700/,/chmod 700 rex/c\
    :
}' infra/probe.sh >"$tmp/probe"
for phase in start reconnect; do
    env -i HOME="$tmp" PATH=/usr/bin:/bin USER="$USER" SHELL=/bin/sh /bin/sh "$tmp/probe" "$phase" "$name" unused copy unused > "$tmp/$phase"
    jq -es --arg name "$name" 'select(length==3 and .[2]==$name) | [.[0].host_id, (.[1].sessions[] | select(.label==$name) | .session_id)] | select(length==2 and all(.[];type=="string" and length>0))' "$tmp/$phase" > "$tmp/$phase.ids"
done
cmp "$tmp/start.ids" "$tmp/reconnect.ids"
echo "Rex host, session and task result verified"
