#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
cargo build --locked --release --no-default-features --features credentials --bin rex-credentials --target x86_64-unknown-linux-musl --target-dir target/worker
