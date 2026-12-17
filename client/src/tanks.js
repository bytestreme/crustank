import { Container, Graphics } from "pixi.js";

import { merge } from "./entities.js";

const ANGLES = [0, Math.PI, -Math.PI / 2, Math.PI / 2];
const STEPS = [
  { x: 0, y: -1 },
  { x: 0, y: 1 },
  { x: -1, y: 0 },
  { x: 1, y: 0 },
];

export function createTanks(core, { fieldTiles, scale }) {
  const rules = new core.Tanks(fieldTiles);
  const bodySize = core.body_size();
  const bulletSize = core.bullet_size();
  const bulletSpeed = core.bullet_speed();
  const bullets = new Graphics();
  let me = null;

  function own() {
    return { id: me, x: rules.tank_x(me), y: rules.tank_y(me), direction: rules.tank_direction(me) };
  }

  function flown(bullet, ticks) {
    const step = STEPS[bullet.direction];
    return {
      ...bullet,
      x: bullet.x + step.x * bulletSpeed * ticks,
      y: bullet.y + step.y * bulletSpeed * ticks,
    };
  }

  function between({ before, after, progress }) {
    if (before === null) {
      return [];
    }
    return before.things.bullets.map((from) => {
      const to = after?.things.bullets.find((bullet) => bullet.id === from.id) ?? from;
      return { x: from.x + (to.x - from.x) * progress, y: from.y + (to.y - from.y) * progress };
    });
  }

  return {
    words: { move: "drive", fire: "Fire", lost: "Destroyed", pilots: ["player", "neural", "A*", "random"] },
    below: bullets,
    above: new Container(),
    setTile: (index, code) => rules.set_tile(index, code),
    nothing: () => ({ bullets: [] }),
    whole: (snapshot) => ({ bullets: snapshot.bullets }),

    changed(things, delta, ticks) {
      const flying = things.bullets.map((bullet) => flown(bullet, ticks));
      return { bullets: merge(flying, delta.bullets, delta.goneThings) };
    },

    predict(mine, bodies, _, commands) {
      me = mine.id;
      rules.clear_tanks();
      for (const body of bodies) {
        rules.put_tank(body.id, body.x, body.y, body.direction);
      }
      for (const command of commands) {
        rules.step(me, command.direction ?? -1);
      }
      return own();
    },

    advance(direction) {
      rules.step(me, direction ?? -1);
      return own();
    },

    createBody(colors) {
      const size = bodySize * scale;
      const half = size / 2;
      return new Graphics()
        .rect(-half, -half, size * 0.24, size)
        .rect(half - size * 0.24, -half, size * 0.24, size)
        .fill(colors.tracks)
        .rect(-size * 0.3, -size * 0.38, size * 0.6, size * 0.76)
        .fill(colors.hull)
        .rect(-size * 0.06, -half, size * 0.12, size * 0.52)
        .fill(0xe8eef2);
    },

    pose(view, body) {
      view.rotation = ANGLES[body.direction];
    },

    draw(things, moment) {
      const size = bulletSize * scale;
      bullets.clear();
      for (const bullet of moment === null ? things.bullets : between(moment)) {
        bullets.rect(bullet.x * scale, bullet.y * scale, size, size).fill(0xfff2b3);
      }
    },
  };
}
