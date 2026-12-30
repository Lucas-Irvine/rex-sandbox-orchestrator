#!/bin/bash
# Run on the operator machine. Install an inert workload launcher, never a login.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $# = 1 && "$1" =~ ^[a-z][a-z0-9-]{0,23}$ ]] || exit 2
./scripts/build-credentials.sh
name=$1
host=rbox-$name
rbox doctor "$name" | jq -e --arg host "$host" '.identity=="verified" and .host==$host' >/dev/null
ssh -oBatchMode=yes -oForwardAgent=no "$host" 'set -eu
umask 077
test -x ~/.local/bin/claude
test ! -e ~/.config/rex-bedrock/federation.json
mkdir -p ~/.config/rex-bedrock
cd ~/.config/rex-bedrock
cat >aws-config <<CONFIG
[profile rex]
region = us-east-1
credential_process = /home/worker/.local/bin/rex-credentials
CONFIG'
for item in target/worker/x86_64-unknown-linux-musl/release/rex-credentials:rex-credentials scripts/claude-azure:claude-azure; do
    src="${item%:*}"
    dest="${item#*:}"
    ssh -oBatchMode=yes -oForwardAgent=no "$host" "set -eu; umask 077; cd ~/.local/bin; if test -e '$dest'; then cmp - '$dest'; else install -m 700 /dev/stdin '$dest'; fi" <"$src"
done
