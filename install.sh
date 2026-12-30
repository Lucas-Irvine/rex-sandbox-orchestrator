#!/bin/sh
set -eu
cd "$(dirname "$0")"
case "${1:-}" in
    "") clients="" ;;
    --codex) clients=".codex" ;;
    --claude) clients=".claude" ;;
    --both) clients=".codex .claude" ;;
    *) echo "Usage: ./install.sh [--codex|--claude|--both]" >&2; exit 2 ;;
esac
prefix=${PREFIX:-"$HOME/.local"}
for client in $clients; do
    dest="$HOME/$client/skills/rbox-fleet"
    if test -e "$dest" && ! diff -qr skills/rbox-fleet "$dest" >/dev/null; then
        echo "Review existing skill at $dest before replacing it." >&2
        exit 1
    fi
done
if test -z "${RBOX_LINUX_RUNNER:-}"; then
    ./scripts/build-runner.sh
    export RBOX_LINUX_RUNNER="$PWD/target/worker/x86_64-unknown-linux-musl/release/rbox-runner"
fi
cargo build --release --locked --bin rbox
mkdir -p "$prefix/bin"
staged=$(mktemp "$prefix/bin/.rbox.XXXXXXXX")
trap 'rm -f "$staged"' EXIT
install -m 755 "${CARGO_TARGET_DIR:-target}/release/rbox" "$staged"
mv -f "$staged" "$prefix/bin/rbox"
umask 077
for client in $clients; do
    dest="$HOME/$client/skills/rbox-fleet"
    mkdir -p "$HOME/$client/skills"
    if ! test -e "$dest"; then cp -R skills/rbox-fleet "$dest"; fi
done
"$prefix/bin/rbox" --version
