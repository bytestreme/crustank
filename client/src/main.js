import { Application, Container, Graphics } from "pixi.js";
import protobuf from "protobufjs";

import loadCore, * as core from "../pkg/crustank_wasm.js";
import schemaText from "../../proto/crustank.proto?raw";
import { createBombers } from "./bombers.js";
import { createViews, merge } from "./entities.js";
import { hud } from "./hud.js";
import { connect } from "./link.js";
import { createTanks } from "./tanks.js";
import { touch } from "./touch.js";
import { createWalls } from "./walls.js";
import "./style.css";

const PROTOCOL_VERSION = 10;
const PARAMS = new URLSearchParams(location.search);
const SECURE = location.protocol === "https:";
const SERVER = PARAMS.get("server") ?? (SECURE ? location.host : "127.0.0.1:3000");
const ROOM = ["/tanks", "/bombers"].find((room) => location.pathname.startsWith(room)) ?? "";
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
const GAMES = [createTanks, createBombers];
const GAME_LINKS = ["tanks", "bombers"];
const NEURAL = 1;
const HUNTER = 2;
const REPEATED_INPUTS = 16;

let SCALE = 3;
let TILE = 0;
let BODY_SIZE = 0;
let FIELD_SIZE = 0;
let VIEW_SIZE = 0;
let TICK_MS = 0;

const KEYS = {
  ArrowUp: 0,
  ArrowDown: 1,
  ArrowLeft: 2,
  ArrowRight: 3,
};

const FIRE_KEY = "Space";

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
const bodiesLayer = new Container();
const drawBodies = createViews(
  bodiesLayer,
  (body) => game.createBody(colorsOf(body.id)),
  place,
);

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
let latest = null;
let link = null;
let myId = null;
let walls = null;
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
  document.getElementById("tanks").href = `/${location.search}`;
  document.getElementById("bombers").href = `/bombers${location.search}`;
  for (const id of ["keys", "stick", "fire"]) {
    document.getElementById(id).hidden = WATCH;
  }
  hud.delay(LAG);
}

async function start() {
  showModes();
  await loadCore();
  TILE = core.tile();
  BODY_SIZE = core.body_size();
  TICK_MS = 1000 / core.tick_rate();

  await app.init({ background: 0x1d2226 });
  fieldEl.append(app.canvas);
  app.stage.addChild(world);

  const schema = protobuf.parse(schemaText).root;
  ServerMessage = schema.lookupType("crustank.ServerMessage");
  ClientMessage = schema.lookupType("crustank.ClientMessage");
  Delta = schema.lookupType("crustank.Delta");
  Snapshot = schema.lookupType("crustank.Snapshot");
  Status = schema.lookupType("crustank.Status");
  Leaderboard = schema.lookupType("crustank.Leaderboard");
  link = await connect({
    server: SERVER,
    room: ROOM,
    secure: SECURE,
    watch: WATCH,
    onlyWebSocket: ONLY_WEBSOCKET,
    onOpen: (name) => hud.link("open", name),
    onClose: showDisconnected,
    onMessage: (bytes) => delayed(() => receive(bytes)),
  });
  setInterval(tick, TICK_MS);
  setInterval(ping, hud.PING_EVERY_MS);
  app.ticker.add(frame);
}

function showDisconnected() {
  hud.link("disconnected");
  hud.lost("Connection lost", "reload the page to come back");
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

function openField({ game: kind, fieldTiles, viewTiles, chunkTiles }) {
  SCALE = fittingScale(viewTiles * TILE);
  FIELD_SIZE = fieldTiles * TILE * SCALE;
  VIEW_SIZE = viewTiles * TILE * SCALE;
  app.renderer.resize(VIEW_SIZE, VIEW_SIZE);
  game = GAMES[kind](core, { fieldTiles, scale: SCALE });
  walls = createWalls({ fieldTiles, chunkTiles, size: TILE * SCALE, setTile: game.setTile });
  world.addChild(createGrid(), walls.layer, game.below, bodiesLayer, game.above);
  hud.words(game.words);
  document.getElementById(GAME_LINKS[kind]).className = "current";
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
    openField(message.welcome);
    return;
  }
  if (game === null) {
    return;
  }
  if (message.kind === "leaderboard") {
    renderScores(Leaderboard.toObject(message.leaderboard, { defaults: true }));
    return;
  }
  if (message.kind === "walls") {
    message.walls.chunks.forEach(walls.unpack);
    return;
  }
  if (message.kind === "snapshot") {
    const snapshot = Snapshot.toObject(message.snapshot, { defaults: true });
    if (latest !== null && snapshot.tick <= latest.tick) {
      return;
    }
    latest = { tick: snapshot.tick, bodies: snapshot.bodies, things: game.whole(snapshot) };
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
    hud.life(latest.bodies.some((body) => body.id === myId));
  }
  remember(latest);
  reconcile();
}

function remember(state) {
  const sample = performance.now() - state.tick * TICK_MS;
  clockOffset = clockOffset === null ? sample : Math.min(sample, clockOffset + 0.5);

  snapshots.push({
    tick: state.tick,
    bodies: new Map(state.bodies.map((body) => [body.id, body])),
    things: state.things,
  });
  if (snapshots.length > SNAPSHOT_LIMIT) {
    snapshots.shift();
  }
}

function reconcile() {
  const mine = latest.bodies.find((body) => body.id === myId);
  if (!PREDICT || mine === undefined) {
    predicted = null;
    retarget();
    return;
  }

  predicted = game.predict(mine, latest.bodies, latest.things, pending);
  retarget();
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
  return Math.abs(from.x - to.x) + Math.abs(from.y - to.y) > BODY_SIZE;
}

function frame() {
  hud.frame();
  if (latest === null) {
    return;
  }
  const now = performance.now();
  const moment = timeline(now);
  const bodies = latest.bodies.map((body) => {
    if (body.id === myId && own !== null) {
      return { ...predicted, ...shownOwn(now) };
    }
    return SMOOTH ? between(body, moment) : body;
  });
  drawBodies(bodies);
  game.draw(latest.things, SMOOTH ? moment : null, (now - clockOffset) / TICK_MS);
  follow(bodies.find((body) => body.id === myId));
}

function follow(body) {
  if (body === undefined) {
    return;
  }
  const farthest = Math.max(0, FIELD_SIZE - VIEW_SIZE);
  const half = (BODY_SIZE * SCALE) / 2;
  const left = body.x * SCALE + half - VIEW_SIZE / 2;
  const top = body.y * SCALE + half - VIEW_SIZE / 2;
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

function between(body, moment) {
  const from = moment.before?.bodies.get(body.id);
  const to = moment.after?.bodies.get(body.id);
  if (from === undefined || to === undefined || isJump(from, to)) {
    return to ?? from ?? body;
  }
  return {
    id: body.id,
    x: from.x + (to.x - from.x) * moment.progress,
    y: from.y + (to.y - from.y) * moment.progress,
    direction: moment.progress < 0.5 ? from.direction : to.direction,
  };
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
    predicted = game.advance(direction);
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

function place(view, body) {
  const half = (BODY_SIZE * SCALE) / 2;
  view.position.set(body.x * SCALE + half, body.y * SCALE + half);
  game.pose(view, body);
}

function colorsOf(id) {
  return !WATCH && id === myId ? MY_COLORS : OTHER_COLORS[id % OTHER_COLORS.length];
}

function applyDelta(delta) {
  if (latest === null) {
    latest = { tick: delta.tick, bodies: [], things: game.nothing() };
  }
  latest = {
    tick: delta.tick,
    bodies: merge(latest.bodies, delta.bodies, delta.goneBodies),
    things: game.changed(latest.things, delta, delta.tick - latest.tick),
  };
  delta.chunks.forEach(walls.unpack);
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
  const name = part("span", "", `${isMine ? "you, " : ""}${game.words.pilots[pilot]} ${id}`);
  if (pilot !== 0) {
    name.append(part("small", "", `bot, +${pingMs} ms`));
  } else if (pingMs > 0) {
    name.append(part("small", "", `${pingMs} ms`));
  }
  line.append(part("span", "place", place), chip, name, part("b", "", score));
  return line;
}

function createGrid() {
  const step = BODY_SIZE * SCALE;
  const grid = new Graphics();
  for (let line = step; line < FIELD_SIZE; line += step) {
    grid.moveTo(line, 0).lineTo(line, FIELD_SIZE);
    grid.moveTo(0, line).lineTo(FIELD_SIZE, line);
  }
  grid.stroke({ width: 1, color: 0x2a3137 });
  return grid;
}
