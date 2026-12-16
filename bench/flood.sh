#!/bin/bash
set -u

BIN=$(realpath "${BIN:-target/release}")
LIMIT=${LIMIT:-10000}
UDP_SPEED=${UDP_SPEED:-1400000}
GAME=10.77.0.1
PORT=3000
NETWORK_CPU=0
SERVER_CPUS=0-3
PLAYER_CPUS=4-6
FLOOD_CPUS="7 8"
LOG=$(mktemp -d)
[ "$(id -u)" = 0 ] || { echo "run me as root"; exit 1; }
command -v hping3 > /dev/null || { echo "install hping3"; exit 1; }
modprobe pktgen
ulimit -n 100000
trap 'calm; stop_game; tear_down 2> /dev/null; rm -rf "$LOG"' EXIT

in_space() { ip netns exec "$@"; }

set_up() {
  ip link add br-tanks type bridge
  ip link set br-tanks up
  local host=1
  for space in game players flood; do
    ip netns add $space
    ip link add $space-out type veth peer name eth0 netns $space
    ip link set $space-out master br-tanks up
    ip -n $space link set lo up
    ip -n $space addr add 10.77.0.$host/24 dev eth0
    ip -n $space link set eth0 up
    host=$((host + 1))
  done
  in_space game ethtool -K eth0 gro on
  in_space game sh -c 'echo 1 > /sys/class/net/eth0/threaded'
  sleep 0.5
  NAPI=$(pgrep 'napi/eth0' | head -1)
  taskset -pc $NETWORK_CPU "$NAPI" > /dev/null
  in_space players ping -c 1 -W 1 $GAME > /dev/null
}

tear_down() {
  for space in game players flood; do
    ip link del $space-out
    ip netns del $space
  done
  ip link del br-tanks
}

start_game() {
  HOST=0.0.0.0 PORT=$PORT WORLD=64 in_space game taskset -c $SERVER_CPUS "$BIN/crustank-server" > "$LOG/server" 2>&1 &
  sleep 1
  SERVER=$(pgrep -f "^$BIN/crustank-server")
  PORT=$PORT LIMIT=$1 in_space game "$BIN/crustank-shield" eth0 > "$LOG/shield" 2>&1 &
  sleep 1
  grep -q driver "$LOG/shield" || { cat "$LOG/shield"; exit 1; }
}

stop_game() {
  pkill crustank-bots
  pkill -INT crustank-shield
  pkill crustank-server
  wait 2> /dev/null
}

udp_flood() {
  local mac
  mac=$(in_space game cat /sys/class/net/eth0/address)
  in_space flood sh -c "
    for thread in /proc/net/pktgen/kpktgend_*; do echo rem_device_all > \$thread; done
    for cpu in $FLOOD_CPUS; do
      echo \"add_device eth0@\$cpu\" > /proc/net/pktgen/kpktgend_\$cpu
      for option in 'count 0' 'pkt_size 60' 'dst $GAME' 'dst_mac $mac' 'src_min 10.77.0.3' 'src_max 10.77.0.3' \
        'udp_dst_min $PORT' 'udp_dst_max $PORT' 'ratep $((UDP_SPEED / 2))'; do
        echo \"\$option\" > /proc/net/pktgen/eth0@\$cpu
      done
    done
    echo start > /proc/net/pktgen/pgctrl" &
}

syn_flood() {
  for cpu in $FLOOD_CPUS; do
    in_space flood taskset -c $cpu hping3 -q --flood -S -p $PORT $GAME > /dev/null 2>&1 &
  done
}

no_flood() { :; }

calm() {
  in_space flood sh -c 'echo stop > /proc/net/pktgen/pgctrl' 2> /dev/null
  pkill hping3
}

play() {
  in_space players taskset -c $PLAYER_CPUS timeout "$1" "$BIN/crustank-bots" "$2" load "$3" > "$4" 2>&1
}

count() { in_space game cat /sys/class/net/eth0/statistics/rx_packets; }
network_time() { awk '{print $1}' "/proc/$NAPI/schedstat"; }
server_time() { awk '{print $14 + $15}' "/proc/$SERVER/stat"; }
last_whole() { grep "^bots: $1" "$2" | tail -2 | head -1 | sed -E 's/.*median ([0-9]+) ms, p99 ([0-9]+) ms, longest ([0-9]+) ms.*/\1 \2 \3/'; }

measure() {
  local url=$1 limit=$2 flood=$3 packets network server longest median p99 joined
  start_game "$limit"
  play 19 10 "$url" "$LOG/players" &
  local players=$!
  sleep 2
  $flood
  sleep 2
  packets=$(count) network=$(network_time) server=$(server_time)
  sleep 10
  packets=$((($(count) - packets) / 10))
  network=$((($(network_time) - network) / 100000000))
  server=$((($(server_time) - server) * 100 / $(getconf CLK_TCK) / 10))
  play 5.5 100 "$url" "$LOG/newcomers"
  calm
  wait $players
  stop_game
  read -r _ _ longest <<< "$(last_whole 'pause' "$LOG/players")"
  read -r median p99 _ <<< "$(last_whole 'answer' "$LOG/players")"
  joined=$(grep -o '[0-9]* connected' "$LOG/newcomers" | tail -1 | cut -d' ' -f1)
  printf '%-12s %-9s limit %-6s %8d packets/s | answer %5s ms, p99 %5s ms | longest pause %5s ms | joined %3s of 100 | network core %3d%%, server %3d%%\n' \
    "${url%%:*}" "$flood" "$limit" "$packets" "$median" "$p99" "$longest" \
    "${joined:-0}" "$network" "$server"
}

tear_down 2> /dev/null
set_up
for url in ws://$GAME:$PORT/ws https://$GAME:$PORT/wt; do
  measure $url 0 no_flood
  for flood in udp_flood syn_flood; do
    measure $url 0 $flood
    measure $url "$LIMIT" $flood
  done
done
