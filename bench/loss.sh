#!/bin/bash
set -eu

PLAYERS=${1:-10}
SECONDS_MEASURED=${2:-60}
BIN=${BIN:-target/release}
DELAY=${DELAY:-50ms}
PORT=${PORT:-3001}
LOG=$(mktemp)
trap 'sudo tc qdisc del dev lo root 2> /dev/null || true; kill ${SERVER:-} 2> /dev/null || true; rm -f "$LOG"' EXIT

for LOSS in 0 1 3; do
  for URL in ws://127.0.0.1:$PORT/ws https://127.0.0.1:$PORT/wt; do
    PORT=$PORT WORLD=64 "$BIN/crustank-server" > /dev/null 2>&1 &
    SERVER=$!
    sleep 1
    sudo tc qdisc add dev lo root netem delay "$DELAY" loss "$LOSS%" limit 100000
    timeout "$SECONDS_MEASURED" "$BIN/crustank-bots" "$PLAYERS" load "$URL" > "$LOG" 2>&1 || true
    sudo tc qdisc del dev lo root
    kill $SERVER
    wait $SERVER 2> /dev/null || true
    grep '^bots: pause' "$LOG" | sed 1d | awk -v loss="$LOSS" -v url="$URL" -v players="$PLAYERS" '
      { gsub(/,/, ""); lines++; if ($12 > longest) longest = $12; pauses += $14 }
      END { printf "%s%% lost, %s: longest pause %d ms, pauses of 100 ms or more: %.1f per player a minute\n", loss, url, longest, pauses / players / (lines * 5) * 60 }'
  done
done
