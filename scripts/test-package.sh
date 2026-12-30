#!/bin/sh
# Run the installed CLI through a fake Rex transport and a real offline guest.
set -eu
umask 077
bin=${1:-"$HOME/.local/bin/rbox"}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export TEST_HOME="$HOME" TEST_PATH="$PATH" TEST_DATA="$tmp"
export HOME="$tmp"
cat > "$tmp/rex" <<'STUB'
#!/bin/sh
set -eu
case "$*" in
*"hosts --json") echo '{"hosts":[{"held":false,"host":{"host_id":"a","label":"a","endpoints":["ssh://a"]}}]}' ;;
*"ssh://a api"*) echo '{"host_id":"a"}' ;;
*"api call server.status") echo '{"host_id":"c"}' ;;
*"window ls"*) echo '{"session_id":"session:c","windows":[{"window_id":"window:c"}]}' ;;
*"block ls"*) echo '{"blocks":[{"block_id":"block:c","window_id":"window:c"}]}' ;;
*"ls --json") echo '{"sessions":[{"session_id":"session:a"}]}' ;;
*"new demo"*) echo '{"session_id":"session:c","initial_windows":[{"window_id":"window:c","block_ids":["block:c"]}]}' ;;
*"block rename"*) exit 0 ;;
*" cp "*" :./")
    while [ "$1" != -r ]; do shift; done
    /bin/cp -R "$2" "$HOME/transfer"
    test -s "$HOME/transfer/runner"
    ;;
*" run "*"--shell=none"*)
    while [ "$1" != -- ]; do shift; done
    shift
    for task; do :; done
    export HOME="$TEST_HOME" PATH="$TEST_PATH"
    docker run --rm --platform linux/amd64 --network none --cap-drop ALL --security-opt no-new-privileges \
      --user "$(/usr/bin/id -u):$(/usr/bin/id -g)" -e HOME=/tmp -v "$TEST_DATA/transfer:/tmp/$task" \
      alpine:3.22@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f "$@" 2>"$TEST_DATA/error"
    ;;
*" cp "*"result.json"*) for file; do :; done; /bin/cp "$HOME/transfer/result.json" "$file" ;;
*) exit 2 ;;
esac
STUB
chmod 700 "$tmp/rex"
fleet(){ PATH="$tmp" "$bin" fleet "$@"; }
fleet register --provider aws --region west --account demo --host a >/dev/null
fleet create demo/build --workers aws:1 >/dev/null
fleet run demo/build --id smoke --worker aws-01 -- sh -c 'test -z "$(command -v python3)" && printf verified > "$RBOX_OUT/result"' >"$tmp/result" || { cat "$tmp/error"; exit 1; }
grep -q '"result":"verified"' "$tmp/result"
test ! -e "$tmp/transfer/runner"
echo "Installed CLI dispatched embedded runner and collected artifact"
