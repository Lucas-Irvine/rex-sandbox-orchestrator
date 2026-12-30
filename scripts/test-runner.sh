#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
runner="$PWD/target/worker/x86_64-unknown-linux-musl/release/rbox-runner"
test -x "$runner"
docker run --rm -i --platform linux/amd64 --network none --cap-drop ALL \
  --security-opt no-new-privileges --user 65534:65534 -e HOME=/tmp \
  -v "$runner:/worker:ro" alpine:3.22@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f sh -eu <<'TEST'
if command -v python3; then exit 1; fi
mkdir -m 700 /tmp/rbox-probe
cat >/tmp/rbox-probe/input.json <<'JSON'
{"id":"hello","fleet":"project/build","timeout":5,"context":{"brief":"shared"},"command":["sh","-c","cat $RBOX_CONTEXT/brief > $RBOX_OUT/result"]}
JSON
/worker rbox-probe
cat /tmp/rbox-probe/result.json
grep -q '"result":"shared"' /tmp/rbox-probe/result.json
grep -q '"exit":0' /tmp/rbox-probe/result.json
TEST
