import argparse
from pathlib import Path

import crustank
import numpy as np
import torch
from PIL import Image, ImageColor, ImageDraw, ImageFont

from matches import DECISIONS_PER_SECOND, player
from train import NETS

AGES = (0, 0.5, 1, 2, 8, 40)
CAST = ("outside", "hunter", "wanderer", "wanderer")
FIGHTS = 64
TARGET = Path(__file__).parent.parent / "docs" / "ages.gif"
SIZE = 26
TILE = 8
FIELD = SIZE * TILE
TANK = 2 * TILE
BULLET = 4
COLUMNS = 3
GAP = 12
CAPTION = 34
FRAME_TICKS = 2
FRAME_MILLIS = 70
BOOM_FRAMES = 5

PAGE, GROUND, GRID = "#14171a", "#1d2226", "#2a3137"
BRICK, MORTAR = "#b5582e", "#4a2416"
CONCRETE, CONCRETE_EDGE = "#aab4be", "#6f7a85"
COLORS = {
    "outside": ("#8a6a1f", "#f2c14e"),
    "hunter": ("#7d3029", "#e2705f"),
    "wanderer": ("#4f6b3a", "#8fbf5a"),
}
BARREL, SHELL, BOOM = "#e8eef2", "#fff2b3", "#f08a3c"
TEXT, QUIET = "#d7dde3", "#8a949e"

BARRELS = (
    (7, 0, 8, 8),
    (7, 7, 8, 15),
    (0, 7, 8, 8),
    (7, 7, 15, 8),
)
UP_OR_DOWN = (0, 1)


def closest(name, age):
    saved = {float(path.stem): path.stem for path in (NETS / name).glob("*.pt")}
    return f"{name}/{saved[min(saved, key=lambda millions: abs(millions - age))]}"


def title(age):
    if age == 0:
        return "untrained"
    if age < 1:
        return f"{age * 1000:.0f} thousand decisions"
    return f"{age:.0f} million decisions"


def play(net, seconds, seed, filmed=None):
    choose = player(net)
    torch.manual_seed(seed)
    arenas = crustank.Arenas([(SIZE, list(CAST))] * FIGHTS, seed=seed)
    if filmed is not None:
        arenas.start_film()
    seen = arenas.observations()
    film = []
    for _ in range(round(seconds * DECISIONS_PER_SECOND)):
        actions = choose(torch.from_numpy(seen)).byte().numpy()
        seen = arenas.step(actions)[0]
        if filmed is not None:
            kills, deaths = scores(arenas)[filmed]
            film += [(frame, int(kills), int(deaths)) for frame in arenas.film()[filmed]]
    return scores(arenas), film


def scores(arenas):
    return arenas.totals().reshape(FIGHTS, len(CAST), 2)[:, 0].astype(int)


def most_typical(results):
    results = np.stack(results).astype(float)
    far = np.abs(results - results.mean(axis=1, keepdims=True)).sum(axis=(0, 2))
    return int(far.argmin())


def draw_walls(canvas, tiles):
    for line in range(TANK, FIELD, TANK):
        canvas.line((line, 0, line, FIELD), GRID)
        canvas.line((0, line, FIELD, line), GRID)
    for index in tiles.nonzero()[0]:
        x, y = index % SIZE * TILE, index // SIZE * TILE
        if tiles[index] == 1:
            canvas.rectangle((x, y, x + 7, y + 7), MORTAR)
            canvas.rectangle((x, y, x + 6, y + 2), BRICK)
            canvas.rectangle((x, y + 4, x + 2, y + 6), BRICK)
            canvas.rectangle((x + 4, y + 4, x + 7, y + 6), BRICK)
        else:
            canvas.rectangle((x, y, x + 7, y + 7), CONCRETE_EDGE)
            canvas.rectangle((x + 1, y + 1, x + 6, y + 6), CONCRETE)


def draw_tank(canvas, seat, x, y, direction):
    tracks, hull = COLORS[CAST[seat]]
    canvas.rectangle((x, y, x + 15, y + 15), tracks)
    if direction in UP_OR_DOWN:
        canvas.rectangle((x + 4, y, x + 11, y + 15), GROUND)
    else:
        canvas.rectangle((x, y + 4, x + 15, y + 11), GROUND)
    canvas.rectangle((x + 3, y + 3, x + 12, y + 12), hull)
    left, top, right, bottom = BARRELS[direction]
    canvas.rectangle((x + left, y + top, x + right, y + bottom), BARREL)


def draw_field(film, at):
    image = Image.new("RGB", (FIELD, FIELD), GROUND)
    canvas = ImageDraw.Draw(image)
    tiles, tanks, bullets = film[at][0]
    draw_walls(canvas, tiles)
    for x, y in bullets:
        canvas.rectangle((x, y, x + BULLET - 1, y + BULLET - 1), SHELL)
    for seat, x, y, direction in tanks:
        draw_tank(canvas, seat, x, y, direction)
    for age in range(BOOM_FRAMES):
        for x, y in blown_up(film, at - age * FRAME_TICKS):
            radius = 4 + 3 * age
            around = (x + 8 - radius, y + 8 - radius, x + 8 + radius, y + 8 + radius)
            canvas.ellipse(around, outline=BOOM, width=3)
    return image


def blown_up(film, at):
    if at < FRAME_TICKS:
        return []
    alive = {tank[0] for tank in film[at][0][1]}
    before = film[at - FRAME_TICKS][0][1]
    return [(x, y) for seat, x, y, _ in before if seat not in alive]


def draw_page(films, at):
    rows = -(-len(films) // COLUMNS)
    width = COLUMNS * FIELD + (COLUMNS + 1) * GAP
    height = rows * (FIELD + CAPTION + GAP) + GAP
    page = Image.new("RGB", (width, height), PAGE)
    canvas = ImageDraw.Draw(page)
    large, small = ImageFont.load_default(13), ImageFont.load_default(11)
    for index, (age, film) in enumerate(films.items()):
        x = GAP + index % COLUMNS * (FIELD + GAP)
        y = GAP + index // COLUMNS * (FIELD + CAPTION + GAP)
        _, kills, deaths = film[at]
        canvas.text((x, y), title(age), TEXT, font=large)
        canvas.text((x, y + 16), f"kills {kills}   deaths {deaths}", QUIET, font=small)
        page.paste(draw_field(film, at), (x, y + CAPTION))
    return page


def all_colors():
    page = ImageColor.getrgb(PAGE)
    colors = [BRICK, MORTAR, CONCRETE, CONCRETE_EDGE, BARREL, SHELL, BOOM, GROUND, GRID]
    colors += [color for pair in COLORS.values() for color in pair]
    colors = [ImageColor.getrgb(color) for color in colors]
    for text in map(ImageColor.getrgb, (TEXT, QUIET)):
        for step in range(17):
            mix = zip(page, text)
            colors.append(tuple(a + (b - a) * step // 16 for a, b in mix))
    palette = Image.new("P", (1, 1))
    palette.putpalette([channel for color in colors for channel in color])
    return palette


def save(pages, path):
    palette = all_colors()
    frames = [page.quantize(palette=palette, dither=Image.Dither.NONE) for page in pages]
    path.parent.mkdir(exist_ok=True)
    frames[0].save(
        path,
        save_all=True,
        append_images=frames[1:],
        duration=FRAME_MILLIS,
        loop=0,
        optimize=True,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("name", help="training run with saved checkpoints")
    parser.add_argument("--seconds", type=float, default=20)
    parser.add_argument("--seed", type=int, default=1)
    options = parser.parse_args()

    nets = {age: closest(options.name, age) for age in AGES}
    results = [play(net, options.seconds, options.seed)[0] for net in nets.values()]
    print(f"average of {FIGHTS} fights, {options.seconds:.0f} seconds each")
    print(f"{'':>26}{'kills':>8}{'deaths':>8}")
    for (age, net), result in zip(nets.items(), results):
        kills, deaths = result.mean(axis=0)
        print(f"{title(age):>26}{kills:>8.1f}{deaths:>8.1f}  {net}")

    chosen = most_typical(results)
    films = {}
    for (age, net), result in zip(nets.items(), results):
        again, films[age] = play(net, options.seconds, options.seed, chosen)
        assert (again == result).all(), "the fight went another way while filming"
    ticks = len(films[0])
    pages = [draw_page(films, at) for at in range(0, ticks, FRAME_TICKS)]
    save(pages, TARGET)
    shown = ", ".join(f"{film[-1][1]}:{film[-1][2]}" for film in films.values())
    print(f"shown is fight {chosen}: {shown}")
    print(f"{TARGET.name}: {len(pages)} frames, {TARGET.stat().st_size / 1024:.0f} KB")
