const SERVER_URL = "ws://127.0.0.1:3000/ws";
const PROTOCOL_VERSION = 9;
const PARAMS = new URLSearchParams(location.search);
const LAG = Number(PARAMS.get("lag") ?? 0);
const PREDICT = PARAMS.get("predict") !== "0";
const SMOOTH = PARAMS.get("smooth") !== "0";
const REWIND = PARAMS.get("rewind") !== "0";

const SCALE = 3;
const INTERPOLATION_TICKS = 2;
const SNAPSHOT_LIMIT = 8;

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
const OTHER_COLORS = { tracks: 0x4f6b3a, hull: 0x8fbf5a };

const statusEl = document.getElementById("status");
const infoEl = document.getElementById("info");
const fieldEl = document.getElementById("field");
const scoresEl = document.getElementById("scores");

const app = new PIXI.Application();
const world = new PIXI.Container();
const wallsLayer = new PIXI.Container();
const wallChunks = new Map();
const bulletsLayer = new PIXI.Graphics();
const tanksLayer = new PIXI.Container();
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
let socket = null;
let myId = null;
let shownTiles = null;
let shownScores = "";
let ServerMessage = null;
let ClientMessage = null;
let Delta = null;
let Leaderboard = null;

start();

async function start() {
  await wasm_bindgen();
  TILE = wasm_bindgen.tile();
  TANK_SIZE = wasm_bindgen.tank_size();
  BULLET_SIZE = wasm_bindgen.bullet_size();
  BULLET_SPEED = wasm_bindgen.bullet_speed();
  TICK_MS = 1000 / wasm_bindgen.tick_rate();

  await app.init({ background: 0x1d2226 });
  fieldEl.append(app.canvas);
  world.addChild(wallsLayer, bulletsLayer, tanksLayer);
  app.stage.addChild(world);

  const schema = await protobuf.load("crustank.proto");
  ServerMessage = schema.lookupType("crustank.ServerMessage");
  ClientMessage = schema.lookupType("crustank.ClientMessage");
  Delta = schema.lookupType("crustank.Delta");
  Leaderboard = schema.lookupType("crustank.Leaderboard");
  connect();
  setInterval(tick, TICK_MS);
  app.ticker.add(frame);
}

function connect() {
  socket = new WebSocket(SERVER_URL);
  socket.binaryType = "arraybuffer";

  socket.addEventListener("open", () => {
    statusEl.textContent = LAG > 0 ? `connected, artificial delay ${LAG} ms` : "connected";
  });

  socket.addEventListener("close", () => {
    statusEl.textContent = "disconnected";
  });

  socket.addEventListener("message", (event) => {
    const bytes = new Uint8Array(event.data);
    delayed(() => receive(bytes));
  });
}

function delayed(action) {
  if (LAG > 0) {
    setTimeout(action, LAG / 2);
  } else {
    action();
  }
}

function receive(bytes) {
  const message = ServerMessage.decode(bytes);
  if (message.kind === "welcome") {
    if (message.welcome.protocol !== PROTOCOL_VERSION) {
      statusEl.textContent = "protocol version mismatch, reload the page";
      socket.close();
      return;
    }
    myId = message.welcome.id;
    FIELD_TILES = message.welcome.fieldTiles;
    FIELD_SIZE = FIELD_TILES * TILE * SCALE;
    VIEW_SIZE = message.welcome.viewTiles * TILE * SCALE;
    CHUNK_TILES = message.welcome.chunkTiles;
    app.renderer.resize(VIEW_SIZE, VIEW_SIZE);
    shownTiles = new Uint8Array(FIELD_TILES * FIELD_TILES);
    game = new wasm_bindgen.Game(FIELD_TILES);
    world.addChildAt(createGrid(), 0);
    return;
  }
  if (message.kind === "leaderboard") {
    renderScores(Leaderboard.toObject(message.leaderboard, { defaults: true }));
    return;
  }
  const delta = Delta.toObject(message.delta, { defaults: true });
  while (pending.length > 0 && pending[0].sequence <= delta.ack) {
    pending.shift();
  }
  applyDelta(delta);
  const alive = latest.tanks.some((tank) => tank.id === myId);
  infoEl.textContent = alive
    ? `you are player ${myId}, tick ${latest.tick}, unconfirmed commands: ${pending.length}`
    : `you are player ${myId}, destroyed, back in a moment`;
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
  if (socket === null || socket.readyState !== WebSocket.OPEN) {
    return;
  }
  const direction = held.length > 0 ? held[held.length - 1] : null;
  const idle = direction === null && !firing;
  if (idle && wasIdle) {
    return;
  }
  wasIdle = idle;

  sequence += 1;
  const input = { fire: firing, sequence };
  if (direction !== null) {
    input.direction = direction;
  }
  if (firing) {
    input.seenTick = seenTick();
  }
  pending.push(input);
  if (predicted !== null) {
    game.step(myId, direction ?? -1);
    predicted = readPredicted();
    retarget();
  }

  const bytes = ClientMessage.encode({ input }).finish();
  delayed(() => socket.send(bytes));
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
      view = createTankView(tank.id === myId ? MY_COLORS : OTHER_COLORS);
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

function applyDelta(delta) {
  if (latest === null) {
    latest = { tick: delta.tick, tanks: [], bullets: [] };
  }
  const ticks = delta.tick - latest.tick;
  const flying = latest.bullets.map((bullet) => flown(bullet, ticks));
  latest = {
    tick: delta.tick,
    tanks: merge(latest.tanks, delta.tanks, delta.goneTanks),
    bullets: merge(flying, delta.bullets, delta.goneBullets),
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
  const places = [...board.top];
  if (board.own !== null && !places.some((place) => place.id === board.own.id)) {
    places.push(board.own);
  }
  const lines = [
    `players: ${board.players}`,
    ...places.map(({ place, id, score }) => {
      const name = id === myId ? `player ${id} (you)` : `player ${id}`;
      return `${place}. ${name}: ${score}`;
    }),
  ];

  const text = lines.join("\n");
  if (text === shownScores) {
    return;
  }
  shownScores = text;
  scoresEl.replaceChildren(
    ...lines.map((line) => {
      const item = document.createElement("li");
      item.textContent = line;
      return item;
    }),
  );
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
    graphics = new PIXI.Graphics();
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
  const gap = 2;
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
  const inset = 4;
  graphics.rect(x, y, size, size).fill(0x6f7a85);
  graphics.rect(x + inset, y + inset, size - inset * 2, size - inset * 2).fill(0xaab4be);
}

function createGrid() {
  const step = TANK_SIZE * SCALE;
  const grid = new PIXI.Graphics();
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
  return new PIXI.Graphics()
    .rect(-half, -half, size * 0.24, size)
    .rect(half - size * 0.24, -half, size * 0.24, size)
    .fill(colors.tracks)
    .rect(-size * 0.3, -size * 0.38, size * 0.6, size * 0.76)
    .fill(colors.hull)
    .rect(-size * 0.06, -half, size * 0.12, size * 0.52)
    .fill(0xe8eef2);
}
