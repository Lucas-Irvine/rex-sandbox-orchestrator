#!/bin/sh
# Disposable Rex server, synthetic VM inventory, simulated Azure and Claude.
set -eu
umask 077
bin=${1:-"$PWD/target/debug/rbox-fleet"}
tmp=$(mktemp -d /tmp/rbox-hosted.XXXXXXXX)
export HOME="$tmp" RBOX_REX_SOCKET="unix://$tmp/socket"
unset REX_SERVER REX_BLOCK
export PATH="$tmp:$PATH"
mkdir -p "$tmp/.local/bin" "$tmp/.local/share/rbox/fleets"
real=$(command -v rex)
cat > "$tmp/.local/bin/claude-bedrock" <<'SH'
#!/bin/sh
set -eu
case "$1" in
-p)
    case "$RBOX_WORKER" in
    writer) echo 'def double(n): return 2*n' ;;
    tester) printf 'import unittest, calc\nclass T(unittest.TestCase):\n    def test_math(self): self.assertEqual(calc.double(3),6)\n' ;;
    *) exit 9 ;;
    esac
    exit 0 ;;
esac
touch "$HOME/chat"
sleep 60
SH
cat > "$tmp/curl" <<'SH'
#!/bin/sh
set -eu
for url; do :; done
case "$url" in
http://169.254.*) echo '{"access_token":"synthetic"}'; exit 0 ;;
esac
read -r header
test "$header" = 'Authorization: Bearer synthetic'
case "$url" in
*/rbox-a*) vm=a ;;
*/rbox-b*) vm=b ;;
*) exit 3 ;;
esac
case "$url" in
*/start\?*) echo running > "$HOME/$vm" ;;
*/deallocate\?*) echo deallocated > "$HOME/$vm" ;;
*) printf '{"properties":{"vmId":"%s","hardwareProfile":{"vmSize":"small"},"instanceView":{"statuses":[{"code":"PowerState/%s"}]}}}\n' "$vm" "$(cat "$HOME/$vm")" ;;
esac
SH
cat > "$tmp/rex" <<'SH'
#!/bin/sh
case "$*" in
*"hosts --json") echo '{"hosts":[{"held":false,"host":{"host_id":"a","label":"rbox-a","endpoints":["ssh://rbox-a"]}},{"held":false,"host":{"host_id":"b","label":"rbox-b","endpoints":["ssh://rbox-b"]}}]}' ;;
*"ssh://rbox-a api"*) echo '{"host_id":"a"}' ;;
*"ssh://rbox-b api"*) echo '{"host_id":"b"}' ;;
*"ssh://rbox-"*"ls --json") echo '{"sessions":[{"session_id":"session:worker"}]}' ;;
*"ssh://rbox-"*)
    # The guest test uses two real Rex sessions on one disposable server.
    host=$(basename "$4")
    shift 4
    cmd=$1
    shift 3
    exec "$REAL_REX" -S "$RBOX_REX_SOCKET" "$cmd" -s "$host" "$@" ;;
*) exec "$REAL_REX" "$@" ;;
esac
SH
export REAL_REX="$real"
chmod 700 "$tmp/.local/bin/claude-bedrock" "$tmp/curl" "$tmp/rex"
"$real" server run --listen "$RBOX_REX_SOCKET" --state-dir "$tmp/state" >"$tmp/log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true; rm -rf "$tmp"' EXIT
for i in 1 2 3 4 5; do test -S "$tmp/socket" && break; sleep 1; done
id=$("$real" -S "$RBOX_REX_SOCKET" api call server.status |jq -er .host_id)
for host in rbox-a rbox-b; do
    "$real" -S "$RBOX_REX_SOCKET" new "$host" --cwd "$tmp" --json >/dev/null
done
echo deallocated > "$tmp/a"
echo deallocated > "$tmp/b"
jq -n --arg id "$id" '{coordinator:[$id,{provider:"azure",account:"example",region:"westus2"}],hosts:(["a","b"]|map({key:("rbox-"+.),value:{account:"example",region:"westus2",provider:"azure",host:("rbox-"+.),host_id:.,endpoint:("ssh://rbox-"+.),session:"session:worker"}})|from_entries)}' > "$tmp/.local/share/rbox/fleets/inventory"
jq -n --arg id "$id" '{coordinator:$id,subscription:"example",fleet:"demo/build",until:((now|floor)+600),machines:(["a","b"]|map({key:("rbox-"+.),value:{group:"example",size:"small",uuid:.,host_id:.}})|from_entries)}' > "$tmp/pool"
if test "${2:-}" = mixed; then
    inventory="$tmp/.local/share/rbox/fleets/inventory"
    jq '.coordinator[1].provider="blaxel" | .hosts["rbox-a"].provider="aws" | .hosts["rbox-b"].provider="gcp"' "$inventory" >"$tmp/inventory"
    mv "$tmp/inventory" "$inventory"
    "$bin" launch --project demo --provider blaxel --expect-coordinator "$id" --writer aws --tester gcp | jq -e '.chat_block != null and .coordinator=="blaxel"'
    sleep 2
    test -f "$tmp/chat"
    "$bin" status demo/build | jq -e '.workers.writer.provider=="aws" and .workers.tester.provider=="gcp"'
    echo '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | "$bin" serve-tools demo/build | jq -e '(.result.tools|map(.name)) as $names | ($names|index("delegate")!=null) and ($names|index("scale")==null)'
    echo "Registered multi-cloud Rex launch and scoped tools passed"
    exit 0
fi
"$bin" hosted --launch < "$tmp/pool" |jq -e '.chat_block != null'
sleep 2
test -f "$tmp/chat"
if test "$(uname -s)" = Linux; then
    root="$HOME/.local/share/rbox/fleets"
    jq -n --arg id "$id" '{fleet:"demo/build",coordinator:"rbox-control",machine:{group:"example",size:"small",uuid:"c",host_id:$id},utc_minute:0,enabled_at:0}' > "$root/.idle-policy"
    "$bin" idle --apply |jq -e '.active and (.shutdown|not)'
fi
"$bin" inventory |jq -e "(.hosts | length)==2"
"$bin" list |jq -e '.==["demo/build"]'
"$bin" scale demo/build --workers 2 --provider azure
test "$(cat "$tmp/a")$(cat "$tmp/b")" = runningrunning
if test "$(uname -s)" = Linux; then
    for role in writer tester; do
        file=calc.py
        if test "$role" = tester; then file=test_calc.py; fi
        sha=$("$bin" delegate demo/build --worker "$role" --id "$role" --file "$file" "Implement double and tests" | jq -er .commit)
        "$bin" review demo/build "$role" --apply "$sha" | jq -e .applied
    done
    "$bin" check-python demo/build verify "$sha" calc.py test_calc.py |jq -e '.result.exit==0 and (.result.log|contains("Ran 1 test"))'
fi
"$bin" scale demo/build --workers 0 --provider azure
test "$(cat "$tmp/a")$(cat "$tmp/b")" = deallocateddeallocated
jq '.until=0' "$tmp/pool" > "$tmp/.local/share/rbox/fleets/.power-demo-build.pool"
if "$bin" scale demo/build --workers 2 --provider azure; then exit 1; fi
echo "Hosted Rex launch, simulated VM wake, stop and expiry passed"
