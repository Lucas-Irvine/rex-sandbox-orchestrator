#!/bin/sh
# Install the smaller coordinator binary, including the worker payload.
set -eu
cd "$(dirname "$0")/.."
if test -z "${RBOX_LINUX_RUNNER:-}"; then
    ./scripts/build-runner.sh
    export RBOX_LINUX_RUNNER="$PWD/target/worker/x86_64-unknown-linux-musl/release/rbox-runner"
fi
cargo install --locked --path . --no-default-features --features fleet --bin rbox-fleet --root "${PREFIX:-$HOME/.local}"
