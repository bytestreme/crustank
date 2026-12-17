#!/bin/bash
set -eu

TRANSPORT=$1
BOTS=$2
SECONDS_MEASURED=${3:-20}
BIN=${BIN:-target/release}
SERVER_CPUS=${SERVER_CPUS:-0-3}
BOT_CPUS=${BOT_CPUS:-4-9}
PORT=${PORT:-3001}
PROTOCOL=${PROTOCOL:-websocket}
LOG=$(mktemp -d)
ulimit -n 100000

case $PROTOCOL in
  websocket) URL=ws://127.0.0.1:$PORT/ws ;;
  webtransport) URL=https://127.0.0.1:$PORT/wt ;;
  *) echo "unknown protocol $PROTOCOL"; exit 2 ;;
esac

GAME=${GAME:-tanks} TRANSPORT=$TRANSPORT PORT=$PORT WORLD=256 taskset -c "$SERVER_CPUS" "$BIN/crustank-server" > "$LOG/server" 2>&1 &
SERVER=$!
trap 'kill $SERVER ${CROWD:-} 2> /dev/null || true; wait 2> /dev/null; rm -rf "$LOG"' EXIT
sleep 1
kill -0 $SERVER 2> /dev/null || { cat "$LOG/server"; exit 1; }
taskset -c "$BOT_CPUS" "$BIN/crustank-bots" "$BOTS" load "$URL" > "$LOG/bots" 2>&1 &
CROWD=$!
sleep $((BOTS / 200 + 10))

cpu() { awk '{print $14, $15}' /proc/$SERVER/stat; }
read -r USER_BEFORE KERNEL_BEFORE <<< "$(cpu)"
sleep "$SECONDS_MEASURED"
read -r USER_AFTER KERNEL_AFTER <<< "$(cpu)"

TICKS=$(($(getconf CLK_TCK) * SECONDS_MEASURED))
USER_SHARE=$(((USER_AFTER - USER_BEFORE) * 100 / TICKS))
KERNEL_SHARE=$(((KERNEL_AFTER - KERNEL_BEFORE) * 100 / TICKS))
MEMORY=$(awk '/VmRSS/{print int($2 / 1024)}' /proc/$SERVER/status)
DELIVERED=$(grep '^bots: [0-9]' "$LOG/bots" | tail -1 | sed -E 's/^bots: ([0-9]+) connected.* ([0-9]+) msg\/s in.*/\1 connected, \2 msg\/s each/')
TICK=$(grep '^tick' "$LOG/server" | tail -1 | sed -E 's/.*(median [0-9.]+ ms, p99 [0-9.]+ ms).*/\1/')
echo "$TRANSPORT, $PROTOCOL, $BOTS bots: cpu $((USER_SHARE + KERNEL_SHARE))% (program $USER_SHARE%, kernel $KERNEL_SHARE%), $MEMORY MB, tick $TICK, $DELIVERED"
grep '^bots: pause' "$LOG/bots" | tail -1
