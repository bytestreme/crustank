#!/bin/bash
set -euo pipefail

PROGRAMS=${PROGRAMS:-https://github.com/bytestreme/crustank/releases/download/latest/crustank-linux-x64.tar.gz}
HERE=$(dirname "$(realpath "$0")")
[ "$(id -u)" = 0 ] || { echo "run me as root"; exit 1; }

id crustank > /dev/null 2>&1 || useradd --system --no-create-home --shell /usr/sbin/nologin crustank

if [ ! -f /etc/crustank.env ]; then
  cat > /etc/crustank.env <<SETTINGS
HOST=0.0.0.0
PORT=3000
WORLD=64
BOTS=6
LIMIT=1000
INTERFACE=$(ip route show default | awk '{print $5; exit}')
SETTINGS
fi
. /etc/crustank.env

cat > /etc/sysctl.d/90-crustank.conf <<LIMITS
net.core.rmem_max = 4194304
net.core.wmem_max = 4194304
LIMITS
sysctl --quiet --system

ufw allow OpenSSH > /dev/null
ufw allow "$PORT" > /dev/null
ufw --force enable > /dev/null

FRESH=$(mktemp -d)
trap 'rm -rf "$FRESH"' EXIT
case $PROGRAMS in
  http*) curl --fail --silent --show-error --location "$PROGRAMS" | tar -xz -C "$FRESH" ;;
  *) tar -xzf "$PROGRAMS" -C "$FRESH" ;;
esac
mkdir -p /opt/crustank
install -m 755 "$FRESH"/crustank-{server,bots,shield} /opt/crustank/

install -m 644 "$HERE"/crustank-{server,bots,shield}.service /etc/systemd/system/
systemctl daemon-reload
systemctl enable --quiet crustank-server crustank-bots crustank-shield
systemctl restart crustank-shield crustank-server
sleep 5
systemctl --no-pager --lines 0 status crustank-server crustank-bots crustank-shield | grep -E "●|Active"
