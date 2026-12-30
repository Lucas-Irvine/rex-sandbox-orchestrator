#!/bin/sh
# Build the credential-free static worker for the Linux amd64 provider images.
set -eu
cd "$(dirname "$0")/.."
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
cargo build --no-default-features --features runner --locked --target x86_64-unknown-linux-musl --release --bin rbox-runner --target-dir target/worker
