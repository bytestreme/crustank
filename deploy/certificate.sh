#!/bin/bash
set -euo pipefail

TARGET=/etc/crustank
FOUND=$(find /var/lib/caddy/.local/share/caddy/certificates -name "$DOMAIN.crt" -printf '%T@ %p\n' | sort -rn | head -1 | cut -d' ' -f2-)
[ -n "$FOUND" ] || { echo "no certificate for $DOMAIN yet"; exit 1; }

install -d -o crustank -g crustank -m 700 $TARGET
install -o crustank -g crustank -m 600 "${FOUND%.crt}.key" $TARGET/key.new
install -o crustank -g crustank -m 600 "$FOUND" $TARGET/certificate.new
mv $TARGET/key.new $TARGET/key.pem
mv $TARGET/certificate.new $TARGET/certificate.pem
