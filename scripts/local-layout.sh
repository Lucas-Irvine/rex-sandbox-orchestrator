#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
umask 077
tmp=$(mktemp -d /tmp/rbox.XXXXXXXX)
export RBOX_TEST_REX="$(command -v rex)" RBOX_TEST_SOCKET="unix://$tmp/socket"
env -i HOME="$tmp" PATH=/usr/bin:/bin SHELL=/bin/sh USER="$USER" "$RBOX_TEST_REX" server run --listen "$RBOX_TEST_SOCKET" --state-dir "$tmp/state" >"$tmp/server.log" 2>&1 &
pid=$!
cleanup() {
    kill "$pid" 2>/dev/null || true
    wait "$pid" || true
    rm -rf "$tmp"
}
trap cleanup EXIT
cat >"$tmp/rex" <<'END'
#!/bin/sh
exec "$RBOX_TEST_REX" --autostart=false -S "$RBOX_TEST_SOCKET" "$@"
END
chmod 700 "$tmp/rex"
for i in 1 2 3 4 5; do
    if test -S "$tmp/socket"; then break; fi
    sleep 1
done
test -S "$tmp/socket"
unset REX_BLOCK REX_SERVER
PATH="$tmp:$PATH" cargo test --locked --test layout native_layout -- --ignored
