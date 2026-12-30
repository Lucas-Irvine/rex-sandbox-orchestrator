#!/bin/sh
# Run as root via Azure Run Command on the dedicated worker. No keys or tokens.
set -eu
case "${1:-}" in ''|*[!a-z0-9-]*) exit 2;; esac
cloud-init status --wait >/dev/null || test "$?" = 2
id worker
if ! command -v git >/dev/null; then
    apt-get -q update
    DEBIAN_FRONTEND=noninteractive apt-get -y -q install --no-install-recommends git
fi
echo "HOSTKEY $(cat /etc/ssh/ssh_host_ed25519_key.pub)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
curl -fsSL --retry 2 --max-time 90 https://github.com/Azure/azure-relay-bridge/releases/download/v0.16.1/azbridge.0.16.1.linux-x64.tar.gz -o bridge.tgz
echo 'c9e5010b8eefa7cb59766c2dd169c104be5b32a0bb696ac854db55b57883fb3c  bridge.tgz' | sha256sum -c -
install -d /opt/azbridge
tar --no-same-owner -xzf bridge.tgz -C /opt/azbridge
chmod 755 /opt/azbridge/azbridge
cat > /etc/systemd/system/rex-relay.service <<UNIT
[Unit]
Description=Authenticated Azure Relay for Rex
After=network-online.target ssh.socket
Wants=network-online.target
StartLimitIntervalSec=0
[Service]
DynamicUser=yes
StateDirectory=rex-relay
WorkingDirectory=/var/lib/rex-relay
Environment=HOME=/var/lib/rex-relay
ExecStart=/opt/azbridge/azbridge -e sb://$1.servicebus.windows.net/ -T rexssh:127.0.0.1:22
Restart=always
RestartSec=8
NoNewPrivileges=yes
PrivateTmp=yes
ProtectSystem=strict
ProtectHome=yes
[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable --now rex-relay
loginctl enable-linger worker
systemctl is-active rex-relay
echo RELAY_INSTALLED
