#!/bin/bash
set -eu
id worker >/dev/null 2>&1 || useradd -m -s /bin/bash worker
install -o worker -g worker -m 700 -d /home/worker/.ssh
printf '%s\n' 'no-agent-forwarding,no-port-forwarding,no-X11-forwarding __PUBLIC_KEY__' > /home/worker/.ssh/authorized_keys
chown worker:worker /home/worker/.ssh/authorized_keys
chmod 600 /home/worker/.ssh/authorized_keys
if command -v restorecon >/dev/null; then restorecon -R /home/worker/.ssh; fi
mkdir -p /etc/ssh/sshd_config.d
printf '%s\n' 'AllowUsers worker' 'PasswordAuthentication no' 'KbdInteractiveAuthentication no' 'PermitRootLogin no' 'AllowAgentForwarding no' 'AllowTcpForwarding no' > /etc/ssh/sshd_config.d/00-rbox.conf
sshd -t
systemctl reload sshd || systemctl reload ssh
loginctl enable-linger worker
printf 'RBOXHOST %s\n' "$(cut -d' ' -f1,2 /etc/ssh/ssh_host_ed25519_key.pub)" >/dev/ttyS0
