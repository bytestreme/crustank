import { Container, Graphics } from "pixi.js";

import { createViews, merge } from "./entities.js";

const UP = 0;
const LEFT = 2;
const RIGHT = 3;
const FUSE_TICKS = 75;
const BLAST_TICKS = 15;
const HOT_TICKS = 18;
const FIRST_SPEED = 2;

const FLAMES = [
  { width: 0.9, color: 0xe2604f },
  { width: 0.64, color: 0xf0a04b },
  { width: 0.34, color: 0xfff2b3 },
];

const UPGRADES = [
  { back: 0x3d4a8a, icon: bombIcon },
  { back: 0x7d3029, icon: flameIcon },
  { back: 0x2f6b3f, icon: speedIcon },
];

export function createBombers(core, { fieldTiles, scale }) {
  const rules = new core.Bombers(fieldTiles);
  const bodySize = core.body_size();
  const size = bodySize * scale;
  const below = new Container();
  const above = new Container();
  const lying = below.addChild(new Container());
  const burning = below.addChild(new Container());
  const kitEl = document.getElementById("kit");
  let shownKit = "";
  let me = null;
  let tick = 0;

  function own() {
    return { id: me, x: rules.x(), y: rules.y(), direction: rules.direction() };
  }

  function inCell(view, { cellX, cellY }) {
    view.position.set((cellX + 0.5) * size, (cellY + 0.5) * size);
    return view;
  }

  const drawItems = createViews(lying, (item) => inCell(createItem(size, item.upgrade), item));
  const drawBombs = createViews(
    burning,
    (bomb) => inCell(createBomb(size), bomb),
    (view, bomb) => {
      const left = Math.max(0, bomb.explodesAt - tick);
      const burnt = Math.max(0, FUSE_TICKS - left) / 30;
      view.scale.set(1 + 0.07 * Math.sin(burnt * (7 + burnt * 5)));
      view.tint = left < HOT_TICKS ? 0xff9a8a : 0xffffff;
    },
  );
  const drawBlasts = createViews(
    above,
    (blast) => inCell(createBlast(size, blast), blast),
    (view, blast) => {
      view.alpha = Math.min(1, Math.max(0, (blast.endsAt - tick) / BLAST_TICKS) + 0.25);
    },
  );

  function showKit(kit) {
    const text = kit === null ? "" : `${kit.bombs} ${kit.range} ${kit.speed}`;
    if (text === shownKit) {
      return;
    }
    shownKit = text;
    kitEl.hidden = kit === null;
    if (kit !== null) {
      document.getElementById("kit-bombs").textContent = kit.bombs;
      document.getElementById("kit-range").textContent = kit.range;
      document.getElementById("kit-speed").textContent = kit.speed - FIRST_SPEED + 1;
    }
  }

  return {
    words: { move: "walk", fire: "Bomb", lost: "Blown up", pilots: ["player", "neural", "planner", "random"] },
    below,
    above,
    setTile: (index, code) => rules.set_tile(index, code),
    nothing: () => ({ bombs: [], blasts: [], items: [], kit: null }),
    whole: ({ bombs, blasts, items, kit }) => ({ bombs, blasts, items, kit }),

    changed(things, delta) {
      return {
        bombs: merge(things.bombs, delta.bombs, delta.goneThings),
        blasts: merge(things.blasts, delta.blasts, delta.goneThings),
        items: merge(things.items, delta.items, delta.goneThings),
        kit: delta.kit ?? things.kit,
      };
    },

    predict(mine, _, things, commands) {
      me = mine.id;
      rules.clear_bombs();
      for (const bomb of things.bombs) {
        rules.put_bomb(bomb.cellX, bomb.cellY);
      }
      rules.place(mine.x, mine.y, mine.direction, things.kit?.speed ?? FIRST_SPEED);
      for (const command of commands) {
        rules.step(command.direction ?? -1);
      }
      return own();
    },

    advance(direction) {
      rules.step(direction ?? -1);
      return own();
    },

    createBody(colors) {
      const view = new Container();
      const body = new Container();
      const face = new Graphics()
        .roundRect(-size * 0.22, -size * 0.2, size * 0.44, size * 0.26, size * 0.1)
        .fill(0xf3e3cf)
        .rect(-size * 0.12, -size * 0.14, size * 0.07, size * 0.14)
        .rect(size * 0.05, -size * 0.14, size * 0.07, size * 0.14)
        .fill(0x1d2226);
      const shape = new Graphics()
        .circle(0, 0, size * 0.42)
        .fill(colors.tracks)
        .circle(0, -size * 0.03, size * 0.36)
        .fill(colors.hull);
      body.addChild(shape, face);
      view.addChild(new Graphics().ellipse(0, size * 0.38, size * 0.3, size * 0.09).fill(0x12161a), body);
      view.body = body;
      view.face = face;
      return view;
    },

    pose(view, { x, y, direction }) {
      view.face.visible = direction !== UP;
      view.face.x = direction === RIGHT ? size * 0.14 : direction === LEFT ? -size * 0.14 : 0;
      view.body.y = -Math.abs(Math.sin(((x + y) / bodySize) * Math.PI)) * size * 0.08;
    },

    draw(things, _, now) {
      tick = now;
      drawItems(things.items);
      drawBombs(things.bombs);
      drawBlasts(things.blasts);
      showKit(things.kit);
    },
  };
}

function createBomb(size) {
  return bombIcon(new Graphics(), size * 0.8);
}

function createItem(size, upgrade) {
  const { back, icon } = UPGRADES[upgrade];
  const view = new Graphics()
    .roundRect(-size * 0.38, -size * 0.38, size * 0.76, size * 0.76, size * 0.14)
    .fill(back)
    .stroke({ width: Math.max(1, size * 0.05), color: 0xe8eef2 });
  return icon(view, size * 0.56);
}

function createBlast(size, { up, down, left, right }) {
  const view = new Graphics();
  for (const { width, color } of FLAMES) {
    const thick = size * width;
    const end = (cells) => (cells === 0 ? thick / 2 : (cells + width / 2) * size);
    view
      .roundRect(-end(left), -thick / 2, end(left) + end(right), thick, thick * 0.4)
      .roundRect(-thick / 2, -end(up), thick, end(up) + end(down), thick * 0.4)
      .fill(color);
  }
  return view;
}

function bombIcon(view, size) {
  return view
    .circle(0, size * 0.06, size * 0.42)
    .fill(0x0c0e10)
    .stroke({ width: Math.max(1, size * 0.05), color: 0x5a6672 })
    .circle(-size * 0.14, -size * 0.08, size * 0.09)
    .fill(0x87929d)
    .moveTo(size * 0.2, -size * 0.28)
    .lineTo(size * 0.34, -size * 0.44)
    .stroke({ width: Math.max(1, size * 0.08), color: 0x8a6a1f })
    .circle(size * 0.36, -size * 0.46, size * 0.09)
    .fill(0xf2c14e);
}

function flameIcon(view, size) {
  return view
    .moveTo(0, -size * 0.5)
    .quadraticCurveTo(size * 0.46, 0, size * 0.3, size * 0.3)
    .quadraticCurveTo(0, size * 0.6, -size * 0.3, size * 0.3)
    .quadraticCurveTo(-size * 0.46, 0, 0, -size * 0.5)
    .fill(0xf0a04b)
    .circle(0, size * 0.22, size * 0.16)
    .fill(0xfff2b3);
}

function speedIcon(view, size) {
  for (const x of [-0.38, 0.02]) {
    view
      .moveTo(size * x, -size * 0.34)
      .lineTo(size * (x + 0.34), 0)
      .lineTo(size * x, size * 0.34);
  }
  return view.stroke({ width: size * 0.16, color: 0x7fc97a });
}
