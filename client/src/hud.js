const HUD_REFRESH_MS = 500;
const HUD_WINDOW_MS = 5000;
const PING_EVERY_MS = 1000;
const PINGS_AVERAGED = 5;
const GRAPH_BARS = 90;
const LATE_MS = 60;
const RESPAWN_MS = 2000;

const BAR_COLORS = { ok: "#5fb0e2", late: "#f0a04b", lost: "#e2604f", choked: "#b48ae0" };

export const hud = createHud();

function createHud() {
  const element = (id) => document.getElementById(id);
  const notice = element("notice");
  const graph = element("graph");
  const bars = [];
  const updates = [];
  const traffic = { in: [], out: [] };
  const pings = [];
  const waiting = new Map();
  let frames = 0;
  let shown = performance.now();
  let pingId = 0;
  let lastTick = null;
  let lastChoked = 0;
  let lastAt = 0;
  let destroyedAt = null;
  let lostWord = "";

  function text(id, value, mood = "") {
    const target = element(id);
    target.textContent = value;
    target.className = mood;
  }

  function say(title, detail = "") {
    notice.querySelector("strong").textContent = title;
    notice.querySelector("span").textContent = detail;
    notice.classList.remove("hidden");
  }

  function push(bar) {
    bars.push(bar);
    if (bars.length > GRAPH_BARS) {
      bars.shift();
    }
  }

  function forgetOld(list, now) {
    while (list.length > 0 && now - list[0].at > HUD_WINDOW_MS) {
      list.shift();
    }
  }

  function speed(list, now) {
    forgetOld(list, now);
    const seconds = Math.min(HUD_WINDOW_MS, Math.max(now - (list[0]?.at ?? now), 1000)) / 1000;
    const bytes = list.reduce((sum, one) => sum + one.bytes, 0);
    return { bytes: bytes / seconds, messages: list.length / seconds };
  }

  function drawGraph() {
    const ratio = window.devicePixelRatio || 1;
    graph.width = graph.clientWidth * ratio;
    graph.height = graph.clientHeight * ratio;
    const context = graph.getContext("2d");
    const width = graph.width / GRAPH_BARS;
    const largest = Math.max(200, ...bars.map((bar) => bar.bytes));
    bars.forEach((bar, index) => {
      const share = bar.kind === "lost" || bar.kind === "choked" ? 1 : bar.bytes / largest;
      const height = Math.max(2 * ratio, share * (graph.height - 4 * ratio));
      context.fillStyle = BAR_COLORS[bar.kind];
      const x = (GRAPH_BARS - bars.length + index) * width;
      context.fillRect(x, graph.height - height, Math.max(1, width - ratio), height);
    });
  }

  function refresh() {
    const now = performance.now();
    text("fps", String(Math.round((frames * 1000) / (now - shown))));
    frames = 0;
    shown = now;

    for (const way of ["in", "out"]) {
      const { bytes, messages } = speed(traffic[way], now);
      text(`${way}-bytes`, `${(bytes / 1024).toFixed(1)} KB/s`);
      text(`${way}-messages`, `${messages.toFixed(0)} msg/s`);
      text(`${way}-size`, messages > 0 ? `${(bytes / messages).toFixed(0)} B/msg` : "–");
    }
    if (pings.length > 0) {
      const average = pings.reduce((sum, ping) => sum + ping, 0) / pings.length;
      text("ping", `${average.toFixed(0)} ms`, average > 200 ? "bad" : average > 120 ? "warn" : "");
    }

    forgetOld(updates, now);
    const sum = (key) => updates.reduce((total, update) => total + update[key], 0);
    const expected = updates.length + sum("lost") + sum("choked");
    for (const key of ["lost", "choked"]) {
      const percent = expected === 0 ? 0 : (sum(key) * 100) / expected;
      const shownPercent = percent > 0 && percent < 10 ? percent.toFixed(1) : percent.toFixed(0);
      text(key === "lost" ? "loss" : "choke", `${shownPercent}%`, percent > 5 ? "bad" : percent > 0 ? "warn" : "");
    }
    drawGraph();
  }

  function share(used, all) {
    return all < 4096 ? `${used} / ${all} MB` : `${(used / 1024).toFixed(1)} / ${(all / 1024).toFixed(0)} GB`;
  }

  function kilobytes(bytes) {
    return `${(bytes / 1024).toFixed(1)} KB/s`;
  }

  function meter(id, part) {
    const target = element(id);
    target.style.width = `${Math.min(100, part * 100)}%`;
    target.style.background = part > 0.9 ? "var(--bad)" : part > 0.7 ? "var(--warn)" : "";
  }

  setInterval(refresh, HUD_REFRESH_MS);
  return {
    PING_EVERY_MS,

    frame() {
      frames += 1;
      if (destroyedAt !== null) {
        const left = Math.max(0, RESPAWN_MS - (performance.now() - destroyedAt)) / 1000;
        say(lostWord, left > 0 ? `back in ${left.toFixed(1)} s` : "looking for a safe place");
      }
    },

    link(state, name) {
      const pill = element("status");
      pill.textContent = state === "open" ? "connected" : state;
      pill.className = `pill ${state === "open" ? "open" : state === "disconnected" ? "closed" : ""}`;
      for (const way of ["WebTransport", "WebSocket"]) {
        element(way.toLowerCase()).classList.toggle("current", way === name);
      }
      if (state === "open") {
        notice.classList.add("hidden");
      }
    },

    delay(millis) {
      element("delay").textContent = millis > 0 ? `+${millis} ms` : "";
    },

    words({ move, fire, lost, pilots }) {
      lostWord = lost;
      element("move-key").textContent = move;
      element("hunter-name").textContent = pilots.at(2);
      element("fire-word").textContent = fire;
      element("fire-key").textContent = fire.toLowerCase();
    },

    say,

    lost(title, detail) {
      destroyedAt = null;
      say(title, detail);
    },

    life(isAlive) {
      if (isAlive && destroyedAt !== null) {
        destroyedAt = null;
        notice.classList.add("hidden");
      } else if (!isAlive && destroyedAt === null) {
        destroyedAt = performance.now();
      }
    },

    received(bytes) {
      traffic.in.push({ at: performance.now(), bytes });
    },

    sent(bytes) {
      traffic.out.push({ at: performance.now(), bytes });
    },

    update(tick, choked, bytes) {
      const now = performance.now();
      const skipped = lastTick === null ? 0 : Math.max(0, tick - lastTick - 1);
      const held = lastTick === null ? 0 : Math.min(skipped, Math.max(0, choked - lastChoked));
      const lost = skipped - held;
      for (let count = 0; count < held; count += 1) {
        push({ kind: "choked", bytes: 0 });
      }
      for (let count = 0; count < lost; count += 1) {
        push({ kind: "lost", bytes: 0 });
      }
      const isLate = lastTick !== null && now - lastAt > LATE_MS && skipped === 0;
      push({ kind: isLate ? "late" : "ok", bytes });
      updates.push({ at: now, lost, choked: held });
      lastTick = tick;
      lastChoked = choked;
      lastAt = now;
    },

    nextPing() {
      pingId += 1;
      waiting.set(pingId, performance.now());
      waiting.delete(pingId - 10);
      return { id: pingId, lastMs: Math.round(pings.at(-1) ?? 0) };
    },

    pong(id) {
      if (!waiting.has(id)) {
        return;
      }
      pings.push(performance.now() - waiting.get(id));
      waiting.delete(id);
      if (pings.length > PINGS_AVERAGED) {
        pings.shift();
      }
    },

    status({ tickMicros, ticksPerSecond, players, spectators, websockets, webtransports, machine, shield }) {
      element("server").hidden = false;
      text("connections", `${websockets + webtransports} (${websockets} WS, ${webtransports} WT)`);
      if (ticksPerSecond > 0) {
        text("tick-rate", `${ticksPerSecond} /s`, ticksPerSecond < 28 ? "bad" : "");
      }
      text("tick-time", `${(tickMicros / 1000).toFixed(2)} ms`);
      element("players").textContent = `${players} playing${spectators > 0 ? `, ${spectators} watching` : ""}`;

      element("machine").hidden = !machine;
      if (machine) {
        const { cpuPercent, cores, memoryUsedMb, memoryMb, diskUsedMb, diskMb } = machine;
        element("cores").textContent = cores === 1 ? "1 core" : `${cores} cores`;
        text("cpu", `${cpuPercent}%`);
        meter("cpu-meter", cpuPercent / 100);
        text("memory", share(memoryUsedMb, memoryMb));
        meter("memory-meter", memoryUsedMb / Math.max(1, memoryMb));
        text("disk", share(diskUsedMb, diskMb));
        meter("disk-meter", diskUsedMb / Math.max(1, diskMb));
        text("machine-in", kilobytes(machine.receivedBytes));
        text("machine-out", kilobytes(machine.sentBytes));
      }

      element("shield").hidden = !shield;
      if (shield) {
        const { passed, dropped, droppedTotal, addresses, nanos } = shield;
        text("passed", `${passed.toLocaleString("en")}/s`);
        text("dropped", `${dropped.toLocaleString("en")}/s`, dropped > 0 ? "bad" : "");
        text("dropped-total", droppedTotal.toLocaleString("en"));
        text("nanos", nanos > 0 ? `${nanos} ns` : "–");
        element("addresses").textContent = addresses === 1 ? "1 address" : `${addresses} addresses`;
      }
    },
  };
}
