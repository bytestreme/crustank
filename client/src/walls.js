import { Container, Graphics } from "pixi.js";

const BRICK = 1;
const CONCRETE = 2;

export function createWalls({ fieldTiles, chunkTiles, size, setTile }) {
  const layer = new Container();
  const views = new Map();
  const tiles = new Uint8Array(fieldTiles * fieldTiles);
  const perSide = Math.ceil(fieldTiles / chunkTiles);

  function unpack(chunk) {
    const firstColumn = (chunk.index % perSide) * chunkTiles;
    const firstRow = Math.floor(chunk.index / perSide) * chunkTiles;
    for (let cell = 0; cell < chunkTiles * chunkTiles; cell += 1) {
      const column = firstColumn + (cell % chunkTiles);
      const row = firstRow + Math.floor(cell / chunkTiles);
      if (column < fieldTiles && row < fieldTiles) {
        const index = row * fieldTiles + column;
        tiles[index] = (chunk.tiles[cell >> 2] >> ((cell & 3) * 2)) & 3;
        setTile(index, tiles[index]);
      }
    }
    draw(chunk.index, firstColumn, firstRow);
  }

  function draw(chunk, firstColumn, firstRow) {
    let view = views.get(chunk);
    if (view === undefined) {
      view = new Graphics();
      views.set(chunk, view);
      layer.addChild(view);
    }
    view.clear();
    for (let row = firstRow; row < Math.min(firstRow + chunkTiles, fieldTiles); row += 1) {
      for (let column = firstColumn; column < Math.min(firstColumn + chunkTiles, fieldTiles); column += 1) {
        const tile = tiles[row * fieldTiles + column];
        if (tile === BRICK) {
          drawBrick(view, column * size, row * size, size);
        } else if (tile === CONCRETE) {
          drawConcrete(view, column * size, row * size, size);
        }
      }
    }
  }

  return { layer, unpack };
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
