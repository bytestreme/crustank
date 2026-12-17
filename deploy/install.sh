#!/bin/bash
set -euo pipefail

RELEASE=${RELEASE:-https://github.com/bytestreme/crustank/releases/download/latest}
HERE=$(dirname "$(realpath "$0")")
[ "$(id -u)" = 0 ] || { echo "run me as root"; exit 1; }
export DEBIAN_FRONTEND=noninteractive

INTERFACE=$(ip route show default | awk '{print $5; exit}')
ADDRESS=$(ip route get 1.1.1.1 | grep -o 'src [0-9.]*' | cut -d' ' -f2)

if [ ! -f /etc/crustank.env ]; then
  cat > /etc/crustank.env <<SETTINGS
DOMAIN=${DOMAIN:-${ADDRESS//./-}.sslip.io}
WORLD=160
BOTS=40
LIMIT=1000
SETTINGS
elif [ -n "${DOMAIN:-}" ]; then
  sed -i "s/^DOMAIN=.*/DOMAIN=$DOMAIN/" /etc/crustank.env
fi
grep -q '^BOMBERS_' /etc/crustank.env || cat >> /etc/crustank.env <<SETTINGS
BOMBERS_WORLD=88
BOMBERS_BOTS=24
SETTINGS
. /etc/crustank.env

id crustank > /dev/null 2>&1 || useradd --system --no-create-home --shell /usr/sbin/nologin crustank

cat > /etc/sysctl.d/90-crustank.conf <<LIMITS
net.core.rmem_max = 4194304
net.core.wmem_max = 4194304
kernel.bpf_stats_enabled = 1
LIMITS
sysctl --quiet --system

ufw allow OpenSSH > /dev/null
ufw allow 80/tcp > /dev/null
ufw allow 443 > /dev/null
ufw --force enable > /dev/null

FRESH=$(mktemp -d)
trap 'rm -rf "$FRESH"' EXIT
for part in crustank-linux-x64 crustank-page; do
  curl --fail --silent --show-error --location --retry 12 --retry-delay 5 --retry-all-errors \
    --output "$FRESH/$part.tar.gz" "$RELEASE/$part.tar.gz"
  tar -xzf "$FRESH/$part.tar.gz" -C "$FRESH"
done
mkdir -p /opt/crustank
install -m 755 "$FRESH"/crustank-{server,bots,shield} "$HERE/certificate.sh" /opt/crustank/
rm -rf /opt/crustank/page.new
cp -r "$FRESH/page" /opt/crustank/page.new
chmod -R a+rX /opt/crustank
rm -rf /opt/crustank/page
mv /opt/crustank/page.new /opt/crustank/page

command -v caddy > /dev/null || { apt-get update -q; apt-get install -y -q caddy; } > /dev/null
install -m 644 "$HERE/Caddyfile" /etc/caddy/Caddyfile
mkdir -p /etc/systemd/system/caddy.service.d
printf '[Service]\nEnvironment=DOMAIN=%s\n' "$DOMAIN" > /etc/systemd/system/caddy.service.d/crustank.conf
for unit in crustank-{server,bots,bombers,shield,certificate}.service crustank-certificate.timer; do
  sed "s/@INTERFACE@/$INTERFACE/" "$HERE/$unit" > "/etc/systemd/system/$unit"
done
systemctl daemon-reload
systemctl enable --quiet caddy
systemctl restart caddy

echo "waiting for the certificate of $DOMAIN"
for _ in $(seq 60); do
  systemctl start crustank-certificate.service 2> /dev/null && break
  sleep 2
done
[ -f /etc/crustank/certificate.pem ] || { echo "no certificate, see: journalctl -u caddy"; exit 1; }

systemctl enable --quiet --now crustank-certificate.timer
systemctl enable --quiet crustank-server crustank-bots crustank-bombers crustank-shield
systemctl restart crustank-shield crustank-server
sleep 5
for unit in caddy crustank-server crustank-bots crustank-bombers crustank-shield; do
  echo "$unit: $(systemctl is-active $unit)"
done
echo "https://$DOMAIN"
