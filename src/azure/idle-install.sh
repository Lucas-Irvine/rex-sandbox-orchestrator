set -eu
umask 077
export PATH="$HOME/.local/bin:/usr/local/bin:/usr/bin:/bin"
test "$(loginctl show-user "$(id -un)" -p Linger --value)" = yes
cd "$HOME/.local/share/rbox/fleets"
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
cat > "$tmp"
if test -f .idle-policy; then
  test "$(jq -er .fleet .idle-policy)" = "$(jq -er .fleet "$tmp")"
fi
mv "$tmp" .idle-policy
rbox-fleet idle --verify
mkdir -p "$HOME/.config/systemd/user"
cd "$HOME/.config/systemd/user"
cat > rbox-idle.service <<'UNIT'
[Unit]
Description=Check dedicated Rex fleet activity before daily deallocation
[Service]
Type=oneshot
Environment=PATH=%h/.local/bin:/usr/local/bin:/usr/bin:/bin
ExecStart=%h/.local/bin/rbox-fleet idle --apply
TimeoutStartSec=10min
NoNewPrivileges=yes
UNIT
cat > rbox-idle.timer <<'UNIT'
[Unit]
Description=Check Rex fleet every five minutes
[Timer]
OnStartupSec=5min
OnUnitActiveSec=5min
[Install]
WantedBy=timers.target
UNIT
systemctl --user daemon-reload
systemctl --user enable --now rbox-idle.timer
systemctl --user is-active --quiet rbox-idle.timer
