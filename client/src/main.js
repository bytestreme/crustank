import { Application, Container, Graphics } from "pixi.js";
import protobuf from "protobufjs";

import loadCore, * as core from "../pkg/crustank_wasm.js";
import schemaText from "../../proto/crustank.proto?raw";
import { hud } from "./hud.js";
import { touch } from "./touch.js";
import "./style.css";

const PROTOCOL_VERSION = 10;
const PARAMS = new URLSearchParams(location.search);
const SECURE = location.protocol === "https:";
const SERVER = PARAMS.get("server") ?? (SECURE ? location.host : "127.0.0.1:3000");
const LAG = Number(PARAMS.get("lag") ?? 0);
const PREDICT = PARAMS.get("predict") !== "0";
const SMOOTH = PARAMS.get("smooth") !== "0";
const REWIND = PARAMS.get("rewind") !== "0";
const ONLY_WEBSOCKET = PARAMS.get("transport") === "websocket";
const WATCH = PARAMS.has("watch");

const LARGEST_CANVAS = 3072;
const INTERPOLATION_TICKS = 2;
const SNAPSHOT_LIMIT = 8;
const SHOWN_PLACES = 8;
const PILOT_NAMES = ["player", "neural", "A*", "random"];
const NEURAL = 1;
const HUNTER = 2;
const REPEATED_INPUTS = 16;
const WEBTRANSPORT_PATIENCE_MS = 3000;

let SCALE = 3;
let TILE = 0;
let FIELD_TILES = 0;
let TANK_SIZE = 0;
let BULLET_SIZE = 0;
let BULLET_SPEED = 0;
let FIELD_SIZE = 0;
let VIEW_SIZE = 0;
let CHUNK_TILES = 0;
let TICK_MS = 0;

const KEYS = {
  ArrowUp: 0,
  ArrowDown: 1,
  ArrowLeft: 2,
  ArrowRight: 3,
};

const FIRE_KEY = "Space";

const ANGLES = [0, Math.PI, -Math.PI / 2, Math.PI / 2];
const STEPS = [
  { x: 0, y: -1 },
  { x: 0, y: 1 },
  { x: -1, y: 0 },
  { x: 1, y: 0 },
];
const TILE_BRICK = 1;
const TILE_CONCRETE = 2;

const MY_COLORS = { tracks: 0x8a6a1f, hull: 0xf2c14e };
const OTHER_COLORS = [
  { tracks: 0x7d3029, hull: 0xe2705f },
  { tracks: 0x2f5d7a, hull: 0x62b0e0 },
  { tracks: 0x4f6b3a, hull: 0x8fbf5a },
  { tracks: 0x5d417a, hull: 0xb48ae0 },
  { tracks: 0x2b6b62, hull: 0x58c4b4 },
  { tracks: 0x7a3a5e, hull: 0xe07ab0 },
  { tracks: 0x7a4a24, hull: 0xe08a3e },
  { tracks: 0x4a5560, hull: 0xb9c4ce },
  { tracks: 0x3d4a8a, hull: 0x7f93f0 },
  { tracks: 0x2f6b3f, hull: 0x5fd07f },
  { tracks: 0x6b4a3a, hull: 0xc09a80 },
];

const fieldEl = document.getElementById("field");
const scoresEl = document.getElementById("scores");

const app = new Application();
const world = new Container();
const wallsLayer = new Container();
const wallChunks = new Map();
const bulletsLayer = new Graphics();
const tanksLayer = new Container();
const tankViews = new Map();

const held = [];
const pending = [];
const snapshots = [];
let firing = false;
let wasIdle = true;
let sequence = 0;
let game = null;
let predicted = null;
let own = null;
let clockOffset = null;
let shownBullets = [];
let latest = null;
let link = null;
let myId = null;
let shownTiles = null;
let shownScores = "";
let receivedBytes = 0;
let ServerMessage = null;
let ClientMessage = null;
let Delta = null;
let Snapshot = null;
let Status = null;
let Leaderboard = null;

start();

function address(changes) {
  const params = new URLSearchParams(location.search);
  for (const [name, value] of Object.entries(changes)) {
    if (value === null) {
      params.delete(name);
    } else {
      params.set(name, value);
    }
  }
  const query = params.toString().replace(/=(?=&|$)/g, "");
  return query === "" ? location.pathname : `?${query}`;
}

function showModes() {
  const links = {
    play: { watch: null },
    watch: { watch: "" },
    webtransport: { transport: null },
    websocket: { transport: "websocket" },
  };
  for (const [id, changes] of Object.entries(links)) {
    document.getElementById(id).href = address(changes);
  }
  document.getElementById(WATCH ? "watch" : "play").className = "current";
  for (const id of ["keys", "stick", "fire"]) {
    document.getElementById(id).hidden = WATCH;
  }
  hud.delay(LAG);
}

async function start() {
  showModes();
  await loadCore();
  TILE = core.tile();
  TANK_SIZE = core.tank_size();
  BULLET_SIZE = core.bullet_size();
  BULLET_SPEED = core.bullet_speed();
  TICK_MS = 1000 / core.tick_rate();

  await app.init({ background: 0x1d2226 });
  fieldEl.append(app.canvas);
  world.addChild(wallsLayer, bulletsLayer, tanksLayer);
  app.stage.addChild(world);

  const schema = protobuf.parse(schemaText).root;
  ServerMessage = schema.lookupType("crustank.ServerMessage");
  ClientMessage = schema.lookupType("crustank.ClientMessage");
  Delta = schema.lookupType("crustank.Delta");
  Snapshot = schema.lookupType("crustank.Snapshot");
  Status = schema.lookupType("crustank.Status");
  Leaderboard = schema.lookupType("crustank.Leaderboard");
  await connect();
  setInterval(tick, TICK_MS);
  setInterval(ping, hud.PING_EVERY_MS);
  app.ticker.add(frame);
}

async function connect() {
  link = (await openWebTransport()) ?? openWebSocket();
}

function showConnected(name) {
  hud.link("open", name);
}

function showDisconnected() {
  hud.link("disconnected");
  hud.lost("Connection lost", "reload the page to come back");
}

function openWebSocket() {
  const socket = new WebSocket(`${SECURE ? "wss" : "ws"}://${SERVER}/${WATCH ? "watch" : "ws"}`);
  socket.binaryType = "arraybuffer";
  socket.addEventListener("open", () => showConnected("WebSocket"));
  socket.addEventListener("close", showDisconnected);
  socket.addEventListener("message", (event) => {
    const bytes = new Uint8Array(event.data);
    delayed(() => receive(bytes));
  });
  return {
    loses: false,
    isOpen: () => socket.readyState === WebSocket.OPEN,
    send: (bytes) => socket.send(bytes),
    close: () => socket.close(),
  };
}

async function openWebTransport() {
  if (ONLY_WEBSOCKET || !("WebTransport" in window)) {
    return null;
  }
  const trust = await howToTrust();
  if (trust === null) {
    return null;
  }
  const transport = new WebTransport(`https://${SERVER}/wt${WATCH ? "/watch" : ""}`, trust);
  let open = false;
  transport.closed
    .catch(() => {})
    .finally(() => {
      if (open) {
        open = false;
        showDisconnected();
      }
    });
  const tooLate = new Promise((_, reject) => {
    setTimeout(() => reject(new Error("no answer over UDP")), WEBTRANSPORT_PATIENCE_MS);
  });
  try {
    await Promise.race([transport.ready, tooLate]);
  } catch {
    transport.close();
    return null;
  }
  open = true;
  showConnected("WebTransport");

  const datagrams = transport.datagrams;
  const writer = (datagrams.createWritable?.() ?? datagrams.writable).getWriter();
  readDatagrams(datagrams.readable).catch(() => {});
  readStreams(transport.incomingUnidirectionalStreams).catch(() => {});
  return {
    loses: true,
    isOpen: () => open,
    send: (bytes) => writer.write(bytes).catch(() => {}),
    close: () => transport.close(),
  };
}

async function howToTrust() {
  try {
    const answer = await fetch(`${location.protocol}//${SERVER}/certificate`);
    if (!answer.ok) {
      return null;
    }
    const pairs = (await answer.text()).match(/../g);
    if (pairs === null) {
      return {};
    }
    const value = Uint8Array.from(pairs, (pair) => Number.parseInt(pair, 16));
    return { serverCertificateHashes: [{ algorithm: "sha-256", value }] };
  } catch {
    return null;
  }
}

async function readDatagrams(readable) {
  const reader = readable.getReader();
  for (;;) {
    const { value, done } = await reader.read();
    if (done) {
      return;
    }
    delayed(() => receive(value));
  }
}

async function readStreams(streams) {
  const reader = streams.getReader();
  for (;;) {
    const { value, done } = await reader.read();
    if (done) {
      return;
    }
    readMessages(value).catch(() => {});
  }
}

async function readMessages(stream) {
  const reader = stream.getReader();
  let left = new Uint8Array(0);
  for (;;) {
    const { value, done } = await reader.read();
    if (done) {
      return;
    }
    const bytes = new Uint8Array(left.length + value.length);
    bytes.set(left);
    bytes.set(value, left.length);
    left = bytes;
    while (left.length >= 4) {
      const end = 4 + new DataView(left.buffer, left.byteOffset).getUint32(0);
      if (left.length < end) {
        break;
      }
      const message = left.subarray(4, end);
      left = left.subarray(end);
      delayed(() => receive(message));
    }
  }
}

function delayed(action) {
  if (LAG > 0) {
    setTimeout(action, LAG / 2);
  } else {
    action();
  }
}

function fittingScale(view) {
  const room = fieldEl.clientWidth * (window.devicePixelRatio || 1);
  const scale = Math.min(room, LARGEST_CANVAS) / view;
  return Math.max(1, Math.floor(scale * TILE)) / TILE;
}

function receive(bytes) {
  const message = ServerMessage.decode(bytes);
  receivedBytes = bytes.length;
  hud.received(bytes.length);
  if (message.kind === "pong") {
    hud.pong(message.pong.id);
    return;
  }
  if (message.kind === "status") {
    hud.status(Status.toObject(message.status, { defaults: true, longs: Number }));
    return;
  }
  if (message.kind === "welcome") {
    if (message.welcome.protocol !== PROTOCOL_VERSION) {
      link?.close();
      hud.lost("A new version is out", "reload the page");
      return;
    }
    myId = message.welcome.id;
    FIELD_TILES = message.welcome.fieldTiles;
    SCALE = fittingScale(message.welcome.viewTiles * TILE);
    FIELD_SIZE = FIELD_TILES * TILE * SCALE;
    VIEW_SIZE = message.welcome.viewTiles * TILE * SCALE;
    CHUNK_TILES = message.welcome.chunkTiles;
    app.renderer.resize(VIEW_SIZE, VIEW_SIZE);
    shownTiles = new Uint8Array(FIELD_TILES * FIELD_TILES);
    game = new core.Game(FIELD_TILES);
    world.addChildAt(createGrid(), 0);
    return;
  }
  if (message.kind === "leaderboard") {
    renderScores(Leaderboard.toObject(message.leaderboard, { defaults: true }));
    return;
  }
  if (myId === null) {
    return;
  }
  if (message.kind === "walls") {
    message.walls.chunks.forEach(unpackChunk);
    return;
  }
  if (message.kind === "snapshot") {
    const snapshot = Snapshot.toObject(message.snapshot, { defaults: true });
    if (latest !== null && snapshot.tick <= latest.tick) {
      return;
    }
    latest = { tick: snapshot.tick, tanks: snapshot.bodies, bullets: snapshot.bullets };
    settle(snapshot.ack, snapshot.choked);
    return;
  }
  const delta = Delta.toObject(message.delta, { defaults: true });
  applyDelta(delta);
  settle(delta.ack, delta.choked);
}

function settle(ack, choked) {
  while (pending.length > 0 && pending[0].sequence <= ack) {
    pending.shift();
  }
  hud.update(latest.tick, choked, receivedBytes);
  if (!WATCH) {
    hud.life(latest.tanks.some((tank) => tank.id === myId));
  }
  remember(latest);
  reconcile();
}

function remember(state) {
  const sample = performance.now() - state.tick * TICK_MS;
  clockOffset = clockOffset === null ? sample : Math.min(sample, clockOffset + 0.5);

  snapshots.push({
    tick: state.tick,
    tanks: new Map(state.tanks.map((tank) => [tank.id, tank])),
    bullets: new Map(state.bullets.map((bullet) => [bullet.id, bullet])),
  });
  if (snapshots.length > SNAPSHOT_LIMIT) {
    snapshots.shift();
  }
}

function reconcile() {
  const mine = latest.tanks.find((tank) => tank.id === myId);
  if (!PREDICT || mine === undefined) {
    predicted = null;
    retarget();
    return;
  }

  game.clear_tanks();
  for (const tank of latest.tanks) {
    game.put_tank(tank.id, tank.x, tank.y, tank.direction);
  }
  for (const command of pending) {
    game.step(myId, command.direction ?? -1);
  }
  predicted = readPredicted();
  retarget();
}

function readPredicted() {
  return {
    id: myId,
    x: game.tank_x(myId),
    y: game.tank_y(myId),
    direction: game.tank_direction(myId),
  };
}

function retarget() {
  if (predicted === null) {
    own = null;
    return;
  }
  const now = performance.now();
  if (own === null || !SMOOTH || isJump(own.to, predicted)) {
    own = { from: predicted, to: predicted, start: now };
    return;
  }
  if (own.to.x === predicted.x && own.to.y === predicted.y) {
    return;
  }
  own = { from: shownOwn(now), to: predicted, start: now };
}

function shownOwn(now) {
  const progress = Math.min(1, (now - own.start) / TICK_MS);
  return {
    x: own.from.x + (own.to.x - own.from.x) * progress,
    y: own.from.y + (own.to.y - own.from.y) * progress,
  };
}

function isJump(from, to) {
  return Math.abs(from.x - to.x) + Math.abs(from.y - to.y) > TANK_SIZE;
}

function frame() {
  hud.frame();
  if (latest === null) {
    return;
  }
  const now = performance.now();
  const moment = timeline(now);
  const tanks = latest.tanks.map((tank) => {
    if (tank.id === myId && own !== null) {
      return { ...predicted, ...shownOwn(now) };
    }
    return SMOOTH ? interpolatedTank(tank, moment) : tank;
  });
  shownBullets = SMOOTH ? interpolatedBullets(moment) : latest.bullets;
  render({ tanks, bullets: shownBullets });
  follow(tanks.find((tank) => tank.id === myId));
}

function follow(tank) {
  if (tank === undefined) {
    return;
  }
  const farthest = Math.max(0, FIELD_SIZE - VIEW_SIZE);
  const half = (TANK_SIZE * SCALE) / 2;
  const left = tank.x * SCALE + half - VIEW_SIZE / 2;
  const top = tank.y * SCALE + half - VIEW_SIZE / 2;
  world.position.set(
    -Math.round(Math.min(farthest, Math.max(0, left))),
    -Math.round(Math.min(farthest, Math.max(0, top))),
  );
}

function timeline(now) {
  const renderTick = (now - clockOffset) / TICK_MS - INTERPOLATION_TICKS;
  let before = null;
  let after = null;
  for (const snapshot of snapshots) {
    if (snapshot.tick <= renderTick) {
      before = snapshot;
    } else {
      after = snapshot;
      break;
    }
  }
  const progress =
    before !== null && after !== null ? (renderTick - before.tick) / (after.tick - before.tick) : 0;
  return { before, after, progress };
}

function interpolatedTank(tank, moment) {
  const from = moment.before?.tanks.get(tank.id);
  const to = moment.after?.tanks.get(tank.id);
  if (from === undefined || to === undefined || isJump(from, to)) {
    return to ?? from ?? tank;
  }
  return {
    id: tank.id,
    x: from.x + (to.x - from.x) * moment.progress,
    y: from.y + (to.y - from.y) * moment.progress,
    direction: moment.progress < 0.5 ? from.direction : to.direction,
  };
}

function interpolatedBullets(moment) {
  if (moment.before === null) {
    return [];
  }
  const bullets = [];
  for (const from of moment.before.bullets.values()) {
    const to = moment.after?.bullets.get(from.id);
    if (to === undefined) {
      bullets.push(from);
    } else {
      bullets.push({
        id: from.id,
        x: from.x + (to.x - from.x) * moment.progress,
        y: from.y + (to.y - from.y) * moment.progress,
      });
    }
  }
  return bullets;
}

window.addEventListener("keydown", (event) => {
  const direction = KEYS[event.code];
  if (direction === undefined && event.code !== FIRE_KEY) {
    return;
  }
  event.preventDefault();
  if (event.code === FIRE_KEY) {
    firing = true;
  } else if (!held.includes(direction)) {
    held.push(direction);
  }
});

window.addEventListener("keyup", (event) => {
  const direction = KEYS[event.code];
  if (direction === undefined && event.code !== FIRE_KEY) {
    return;
  }
  if (event.code === FIRE_KEY) {
    firing = false;
  } else {
    const index = held.indexOf(direction);
    if (index !== -1) {
      held.splice(index, 1);
    }
  }
});

window.addEventListener("blur", () => {
  held.length = 0;
  firing = false;
});

function tick() {
  if (WATCH || link === null || !link.isOpen()) {
    return;
  }
  const direction = touch.direction() ?? held.at(-1) ?? null;
  const fire = touch.takeFire() || firing;
  const idle = direction === null && !fire;
  if (idle && wasIdle) {
    if (link.loses && pending.length > 0) {
      sendPending();
    }
    return;
  }
  wasIdle = idle;

  sequence += 1;
  const input = { fire, sequence };
  if (direction !== null) {
    input.direction = direction;
  }
  if (fire) {
    input.seenTick = seenTick();
  }
  pending.push(input);
  if (predicted !== null) {
    game.step(myId, direction ?? -1);
    predicted = readPredicted();
    retarget();
  }

  if (link.loses) {
    sendPending();
  } else {
    const bytes = ClientMessage.encode({ input }).finish();
    post(bytes);
  }
}

function post(bytes) {
  hud.sent(bytes.length);
  delayed(() => link.send(bytes));
}

function ping() {
  if (link !== null && link.isOpen()) {
    post(ClientMessage.encode({ ping: hud.nextPing() }).finish());
  }
}

function sendPending() {
  const inputs = pending.slice(-REPEATED_INPUTS);
  post(ClientMessage.encode({ inputs: { inputs } }).finish());
}

function seenTick() {
  if (!REWIND || latest === null) {
    return 0;
  }
  if (!SMOOTH) {
    return latest.tick;
  }
  const renderTick = (performance.now() - clockOffset) / TICK_MS - INTERPOLATION_TICKS;
  return Math.max(0, Math.floor(renderTick));
}

function render(state) {
  const half = (TANK_SIZE * SCALE) / 2;
  const alive = new Set();

  for (const tank of state.tanks) {
    let view = tankViews.get(tank.id);
    if (view === undefined) {
      view = createTankView(colorsOf(tank.id));
      tankViews.set(tank.id, view);
      tanksLayer.addChild(view);
    }
    view.position.set(tank.x * SCALE + half, tank.y * SCALE + half);
    view.rotation = ANGLES[tank.direction];
    alive.add(tank.id);
  }

  for (const [id, view] of tankViews) {
    if (!alive.has(id)) {
      view.destroy();
      tankViews.delete(id);
    }
  }

  renderBullets(state.bullets);
}

function colorsOf(id) {
  return !WATCH && id === myId ? MY_COLORS : OTHER_COLORS[id % OTHER_COLORS.length];
}

function applyDelta(delta) {
  if (latest === null) {
    latest = { tick: delta.tick, tanks: [], bullets: [] };
  }
  const ticks = delta.tick - latest.tick;
  const flying = latest.bullets.map((bullet) => flown(bullet, ticks));
  latest = {
    tick: delta.tick,
    tanks: merge(latest.tanks, delta.bodies, delta.goneBodies),
    bullets: merge(flying, delta.bullets, delta.goneThings),
  };
  for (const chunk of delta.chunks) {
    unpackChunk(chunk);
  }
}

function flown(bullet, ticks) {
  const step = STEPS[bullet.direction];
  return {
    ...bullet,
    x: bullet.x + step.x * BULLET_SPEED * ticks,
    y: bullet.y + step.y * BULLET_SPEED * ticks,
  };
}

function unpackChunk(chunk) {
  const perSide = Math.ceil(FIELD_TILES / CHUNK_TILES);
  const firstColumn = (chunk.index % perSide) * CHUNK_TILES;
  const firstRow = Math.floor(chunk.index / perSide) * CHUNK_TILES;

  for (let cell = 0; cell < CHUNK_TILES * CHUNK_TILES; cell += 1) {
    const column = firstColumn + (cell % CHUNK_TILES);
    const row = firstRow + Math.floor(cell / CHUNK_TILES);
    if (column < FIELD_TILES && row < FIELD_TILES) {
      const index = row * FIELD_TILES + column;
      shownTiles[index] = (chunk.tiles[cell >> 2] >> ((cell & 3) * 2)) & 3;
      game.set_tile(index, shownTiles[index]);
    }
  }
  drawChunk(chunk.index);
}

function merge(items, changed, goneIds) {
  const result = items.filter((item) => !goneIds.includes(item.id));
  for (const item of changed) {
    const index = result.findIndex((other) => other.id === item.id);
    if (index === -1) {
      result.push(item);
    } else {
      result[index] = item;
    }
  }
  return result;
}

function renderScores(board) {
  const places = board.top.slice(0, SHOWN_PLACES);
  if (board.own !== null && !places.some((place) => place.id === board.own.id)) {
    places[Math.min(places.length, SHOWN_PLACES - 1)] = board.own;
  }
  if (document.getElementById("server").hidden) {
    document.getElementById("players").textContent = `${board.players} playing`;
  }
  renderTeams(board.teams);
  const fresh = JSON.stringify(places);
  if (fresh === shownScores) {
    return;
  }
  shownScores = fresh;
  scoresEl.replaceChildren(...places.map(scoreLine));
}

function renderTeams(teams) {
  const score = (pilot) => teams.find((team) => team.pilot === pilot)?.score;
  const [neural, hunter] = [score(NEURAL), score(HUNTER)];
  const both = neural !== undefined && hunter !== undefined;
  document.getElementById("teams").hidden = !both;
  if (both) {
    document.getElementById("neural-score").textContent = neural;
    document.getElementById("hunter-score").textContent = hunter;
    const share = neural + hunter === 0 ? 0.5 : neural / (neural + hunter);
    document.getElementById("neural-share").style.width = `${share * 100}%`;
  }
}

function scoreLine({ place, id, score, pilot, pingMs }) {
  const isMine = !WATCH && id === myId;
  const line = document.createElement("li");
  line.className = isMine ? "mine" : "";
  const part = (tag, className, content) => {
    const element = document.createElement(tag);
    element.className = className;
    element.textContent = content;
    return element;
  };
  const chip = part("span", "chip", "");
  chip.style.background = `#${colorsOf(id).hull.toString(16).padStart(6, "0")}`;
  const name = part("span", "", `${isMine ? "you, " : ""}${PILOT_NAMES[pilot]} ${id}`);
  if (pilot !== 0) {
    name.append(part("small", "", `bot, +${pingMs} ms`));
  } else if (pingMs > 0) {
    name.append(part("small", "", `${pingMs} ms`));
  }
  line.append(part("span", "place", place), chip, name, part("b", "", score));
  return line;
}

function renderBullets(bullets) {
  const size = BULLET_SIZE * SCALE;
  bulletsLayer.clear();
  for (const bullet of bullets) {
    bulletsLayer.rect(bullet.x * SCALE, bullet.y * SCALE, size, size).fill(0xfff2b3);
  }
}

function drawChunk(chunk) {
  const perSide = Math.ceil(FIELD_TILES / CHUNK_TILES);
  const firstColumn = (chunk % perSide) * CHUNK_TILES;
  const firstRow = Math.floor(chunk / perSide) * CHUNK_TILES;
  const lastColumn = Math.min(firstColumn + CHUNK_TILES, FIELD_TILES);
  const lastRow = Math.min(firstRow + CHUNK_TILES, FIELD_TILES);
  const size = TILE * SCALE;

  let graphics = wallChunks.get(chunk);
  if (graphics === undefined) {
    graphics = new Graphics();
    wallChunks.set(chunk, graphics);
    wallsLayer.addChild(graphics);
  }
  graphics.clear();

  for (let row = firstRow; row < lastRow; row += 1) {
    for (let column = firstColumn; column < lastColumn; column += 1) {
      const tile = shownTiles[row * FIELD_TILES + column];
      if (tile === TILE_BRICK) {
        drawBrick(graphics, column * size, row * size, size);
      } else if (tile === TILE_CONCRETE) {
        drawConcrete(graphics, column * size, row * size, size);
      }
    }
  }
}

function drawBrick(graphics, x, y, size) {
  const gap = size / 12;
  const brickHeight = (size - gap * 3) / 2;
  const brickWidth = (size - gap * 3) / 2;

  graphics.rect(x, y, size, size).fill(0x4a2416);
  graphics
    .rect(x + gap, y + gap, brickWidth, brickHeight)
    .rect(x + gap * 2 + brickWidth, y + gap, brickWidth, brickHeight)
    .rect(x, y + gap * 2 + brickHeight, brickWidth / 2 + gap, brickHeight)
    .rect(x + brickWidth / 2 + gap * 2, y + gap * 2 + brickHeight, brickWidth, brickHeight)
    .rect(x + brickWidth * 1.5 + gap * 3, y + gap * 2 + brickHeight, brickWidth / 2, brickHeight)
    .fill(0xb5582e);
}

function drawConcrete(graphics, x, y, size) {
  const inset = size / 6;
  graphics.rect(x, y, size, size).fill(0x6f7a85);
  graphics.rect(x + inset, y + inset, size - inset * 2, size - inset * 2).fill(0xaab4be);
}

function createGrid() {
  const step = TANK_SIZE * SCALE;
  const grid = new Graphics();
  for (let line = step; line < FIELD_SIZE; line += step) {
    grid.moveTo(line, 0).lineTo(line, FIELD_SIZE);
    grid.moveTo(0, line).lineTo(FIELD_SIZE, line);
  }
  grid.stroke({ width: 1, color: 0x2a3137 });
  return grid;
}

function createTankView(colors) {
  const size = TANK_SIZE * SCALE;
  const half = size / 2;
  return new Graphics()
    .rect(-half, -half, size * 0.24, size)
    .rect(half - size * 0.24, -half, size * 0.24, size)
    .fill(colors.tracks)
    .rect(-size * 0.3, -size * 0.38, size * 0.6, size * 0.76)
    .fill(colors.hull)
    .rect(-size * 0.06, -half, size * 0.12, size * 0.52)
    .fill(0xe8eef2);
}
