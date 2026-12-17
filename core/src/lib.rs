mod area;

use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

pub use area::{Area, VIEW_TILES};

pub const TICK_RATE: u64 = 30;
pub const TILE: i32 = 8;
pub const FIELD_TILES: i32 = 26;
pub const FIELD_SIZE: i32 = FIELD_TILES * TILE;
pub const TANK_SIZE: i32 = 2 * TILE;
pub const TANK_SPEED: i32 = 2;
pub const BULLET_SIZE: i32 = 4;
pub const BULLET_SPEED: i32 = 8;
pub const RELOAD_TICKS: u64 = TICK_RATE / 2;
pub const RESPAWN_TICKS: u64 = 2 * TICK_RATE;
pub const MAX_REWIND: usize = 8;

const SPAWN_STEP: i32 = 4;
const SPAWN_MARGIN: i32 = 1;
const SAFE_DISTANCE: i32 = 12 * TANK_SIZE;
const SPAWN_CHOICES: usize = 16;

const _: () = assert!(BULLET_SPEED < BULLET_SIZE + TILE);
const CELLS_PER_WALL: i32 = 24;
const GRID_CELL: i32 = 8 * TILE;
const MAX_SHIFT: i32 = TILE;

const LEVEL: [&str; FIELD_TILES as usize] = [
    "S...........S...........S.",
    "..........................",
    "..........................",
    "..........................",
    "..........................",
    "..........................",
    "....####....@@....####....",
    "....####....@@....####....",
    "....####..........####....",
    "....####..........####....",
    "..........................",
    "..........................",
    "@@@@....##########....@@@@",
    "@@@@....##########....@@@@",
    "..........................",
    "..........................",
    "....####..........####....",
    "....####..........####....",
    "....####....@@....####....",
    "....####....@@....####....",
    "..........................",
    "..........................",
    "..........######..........",
    "..........######..........",
    "S...........S...........S.",
    "..........................",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tile {
    Empty,
    Brick,
    Concrete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    pub size: i32,
    pub tiles: Vec<Tile>,
}

impl Map {
    pub fn empty(size: i32) -> Self {
        Self {
            size,
            tiles: vec![Tile::Empty; (size * size) as usize],
        }
    }

    pub fn field(&self) -> i32 {
        self.size * TILE
    }

    fn contains(&self, x: i32, y: i32, size: i32) -> bool {
        let max = self.size * TILE - size;
        (0..=max).contains(&x) && (0..=max).contains(&y)
    }

    fn hits_wall(&self, x: i32, y: i32, size: i32) -> bool {
        let last = size - 1;
        for row in y / TILE..=(y + last) / TILE {
            for column in x / TILE..=(x + last) / TILE {
                if self.tiles[(row * self.size + column) as usize] != Tile::Empty {
                    return true;
                }
            }
        }
        false
    }

    fn strike(&mut self, x: i32, y: i32, size: i32) -> bool {
        let last = size - 1;
        let mut struck = false;
        for row in y / TILE..=(y + last) / TILE {
            for column in x / TILE..=(x + last) / TILE {
                let tile = &mut self.tiles[(row * self.size + column) as usize];
                if *tile != Tile::Empty {
                    struck = true;
                }
                if *tile == Tile::Brick {
                    *tile = Tile::Empty;
                }
            }
        }
        struck
    }

    fn fill_cell(&mut self, cell_x: i32, cell_y: i32, tile: Tile) {
        for row in 2 * cell_y..2 * cell_y + 2 {
            for column in 2 * cell_x..2 * cell_x + 2 {
                self.tiles[(row * self.size + column) as usize] = tile;
            }
        }
    }
}

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    pub fn below(&mut self, limit: i32) -> i32 {
        (self.next_u64() % limit as u64) as i32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tank {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub direction: Direction,
    pub ready_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grid {
    side: i32,
    starts: Vec<usize>,
    items: Vec<usize>,
}

impl Grid {
    pub fn new(field: i32, positions: impl Iterator<Item = (i32, i32)> + Clone) -> Self {
        let side = field / GRID_CELL + 1;
        let cell = |(x, y): (i32, i32)| (line(y, side) * side + line(x, side)) as usize;

        let mut starts = vec![0; (side * side) as usize + 1];
        for position in positions.clone() {
            starts[cell(position) + 1] += 1;
        }
        for index in 1..starts.len() {
            starts[index] += starts[index - 1];
        }

        let mut free = starts.clone();
        let mut items = vec![0; starts[starts.len() - 1]];
        for (index, position) in positions.enumerate() {
            let slot = &mut free[cell(position)];
            items[*slot] = index;
            *slot += 1;
        }
        Self {
            side,
            starts,
            items,
        }
    }

    pub fn within(
        &self,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    ) -> impl Iterator<Item = usize> {
        let columns = (line(left, self.side), line(right, self.side));
        let rows = line(top, self.side)..=line(bottom, self.side);
        rows.flat_map(move |row| {
            let from = self.starts[(row * self.side + columns.0) as usize];
            let to = self.starts[(row * self.side + columns.1) as usize + 1];
            self.items[from..to].iter().copied()
        })
    }
}

fn line(position: i32, side: i32) -> i32 {
    position.div_euclid(GRID_CELL).clamp(0, side - 1)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Crowd {
    pub tanks: Vec<Tank>,
    pub grid: Grid,
}

impl Crowd {
    pub fn new(field: i32, tanks: Vec<Tank>) -> Self {
        let grid = grid_of(field, &tanks);
        Self { tanks, grid }
    }
}

fn grid_of(field: i32, tanks: &[Tank]) -> Grid {
    Grid::new(field, tanks.iter().map(|tank| (tank.x, tank.y)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bullet {
    pub id: u32,
    pub owner: u32,
    pub x: i32,
    pub y: i32,
    pub direction: Direction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub tick: u64,
    pub tanks: Vec<Tank>,
    pub bullets: Vec<Bullet>,
    pub next_bullet_id: u32,
    pub scores: BTreeMap<u32, u32>,
    pub respawns: BTreeMap<u32, u64>,
    pub history: VecDeque<Arc<Crowd>>,
    pub map: Map,
    pub spawns: Vec<(i32, i32)>,
}

impl Default for State {
    fn default() -> Self {
        let map = Map {
            size: FIELD_TILES,
            tiles: level(),
        };
        Self::with_map(map, spawn_points())
    }
}

impl State {
    pub fn with_map(map: Map, spawns: Vec<(i32, i32)>) -> Self {
        Self {
            tick: 0,
            tanks: Vec::new(),
            bullets: Vec::new(),
            next_bullet_id: 1,
            scores: BTreeMap::new(),
            respawns: BTreeMap::new(),
            history: VecDeque::new(),
            map,
            spawns,
        }
    }

    pub fn generated(seed: u64, size: i32) -> Self {
        let mut rng = Rng::new(seed);
        let cells = size / 2;
        let mut map = Map::empty(size);

        let mut spawns = Vec::new();
        for cell_y in (SPAWN_MARGIN..cells).step_by(SPAWN_STEP as usize) {
            for cell_x in (SPAWN_MARGIN..cells).step_by(SPAWN_STEP as usize) {
                spawns.push((cell_x * TANK_SIZE, cell_y * TANK_SIZE));
            }
        }

        for _ in 0..cells * cells / CELLS_PER_WALL {
            let tile = if rng.below(5) == 0 {
                Tile::Concrete
            } else {
                Tile::Brick
            };
            let horizontal = rng.below(2) == 0;
            let length = 2 + rng.below(5);
            let start_x = rng.below(cells);
            let start_y = rng.below(cells);
            for offset in 0..length {
                let (cell_x, cell_y) = if horizontal {
                    (start_x + offset, start_y)
                } else {
                    (start_x, start_y + offset)
                };
                if cell_x < cells && cell_y < cells && !near_spawn(cell_x, cell_y) {
                    map.fill_cell(cell_x, cell_y, tile);
                }
            }
        }

        Self::with_map(map, spawns)
    }

    pub fn restart(&mut self, map: Map) {
        let players = std::mem::take(&mut self.scores);
        self.tanks.clear();
        self.bullets.clear();
        self.respawns.clear();
        self.history.clear();
        self.map = map;
        for id in players.into_keys() {
            self.add_tank(id);
        }
    }

    pub fn add_tank(&mut self, id: u32) {
        self.scores.insert(id, 0);
        self.spawn_tank(id);
    }

    fn spawn_tank(&mut self, id: u32) {
        let (x, y) = self.free_spawn(id);
        self.tanks.push(Tank {
            id,
            x,
            y,
            direction: Direction::Up,
            ready_at: 0,
        });
    }

    fn free_spawn(&self, id: u32) -> (i32, i32) {
        let count = self.spawns.len();
        let stride = count.div_ceil(SPAWN_CHOICES);
        let first = Rng::new(self.tick << 32 | u64::from(id)).below(count as i32) as usize;

        let mut best = (self.spawns[first], -1);
        for choice in 0..count.min(SPAWN_CHOICES) {
            let spawn = self.spawns[(first + choice * stride) % count];
            let distance = self.distance_to_tanks(spawn);
            if distance >= SAFE_DISTANCE {
                return spawn;
            }
            if distance > best.1 {
                best = (spawn, distance);
            }
        }
        if best.1 >= TANK_SIZE {
            return best.0;
        }
        self.spawns
            .iter()
            .copied()
            .find(|&spawn| self.distance_to_tanks(spawn) >= TANK_SIZE)
            .unwrap_or(best.0)
    }

    fn distance_to_tanks(&self, (x, y): (i32, i32)) -> i32 {
        self.tanks
            .iter()
            .map(|tank| (tank.x - x).abs().max((tank.y - y).abs()))
            .min()
            .unwrap_or(i32::MAX)
    }

    fn kill(&mut self, index: usize, killer: u32) {
        let victim = self.tanks.remove(index);
        self.respawns.insert(victim.id, self.tick + RESPAWN_TICKS);
        if let Some(score) = self.scores.get_mut(&killer) {
            *score += 1;
        }
    }

    pub fn remove_tank(&mut self, id: u32) {
        self.tanks.retain(|tank| tank.id != id);
        self.bullets.retain(|bullet| bullet.owner != id);
        self.scores.remove(&id);
        self.respawns.remove(&id);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Input {
    pub direction: Option<Direction>,
    pub fire: bool,
    pub rewind: u32,
}

pub type Inputs = BTreeMap<u32, Input>;

pub fn step(state: &mut State, inputs: &Inputs) {
    respawn_tanks(state);
    move_tanks(state, inputs);
    fire_bullets(state, inputs);
    move_bullets(state);
    remember_tanks(state);
    state.tick += 1;
}

fn respawn_tanks(state: &mut State) {
    let mut due = Vec::new();
    for (&id, &at) in &state.respawns {
        if at <= state.tick {
            due.push(id);
        }
    }
    for id in due {
        state.respawns.remove(&id);
        state.spawn_tank(id);
    }
}

pub fn advance(x: i32, y: i32, direction: Direction) -> (i32, i32) {
    match direction {
        Direction::Up => (snap(x), y - TANK_SPEED),
        Direction::Down => (snap(x), y + TANK_SPEED),
        Direction::Left => (x - TANK_SPEED, snap(y)),
        Direction::Right => (x + TANK_SPEED, snap(y)),
    }
}

fn move_tanks(state: &mut State, inputs: &Inputs) {
    let grid = grid_of(state.map.field(), &state.tanks);
    for index in 0..state.tanks.len() {
        let tank = &state.tanks[index];
        if let Some(input) = inputs.get(&tank.id)
            && let Some(direction) = input.direction
        {
            let (x, y) = advance(tank.x, tank.y, direction);
            let free = state.map.contains(x, y, TANK_SIZE)
                && !state.map.hits_wall(x, y, TANK_SIZE)
                && !hits_tank(&state.tanks, &grid, index, x, y);

            let tank = &mut state.tanks[index];
            tank.direction = direction;
            if free {
                tank.x = x;
                tank.y = y;
            }
        }
    }
}

fn fire_bullets(state: &mut State, inputs: &Inputs) {
    let mut shots = Vec::new();
    for tank in &mut state.tanks {
        if let Some(input) = inputs.get(&tank.id)
            && input.fire
            && state.tick >= tank.ready_at
        {
            shots.push((bullet_from(tank, state.next_bullet_id), input.rewind));
            state.next_bullet_id += 1;
            tank.ready_at = state.tick + RELOAD_TICKS;
        }
    }

    for (bullet, rewind) in shots {
        if let Some(bullet) = fast_forward(state, bullet, rewind as usize) {
            state.bullets.push(bullet);
        }
    }
}

fn fast_forward(state: &mut State, mut bullet: Bullet, rewind: usize) -> Option<Bullet> {
    let rewind = rewind.min(state.history.len());
    for ticks_ago in (1..=rewind).rev() {
        fly(&mut bullet);
        if !state.map.contains(bullet.x, bullet.y, BULLET_SIZE) {
            return None;
        }

        let past = &state.history[state.history.len() - ticks_ago];
        if let Some(victim) = struck_tank(&past.tanks, &past.grid, &bullet) {
            let id = past.tanks[victim].id;
            if let Some(index) = state.tanks.iter().position(|tank| tank.id == id) {
                state.kill(index, bullet.owner);
            }
            return None;
        }

        if state.map.strike(bullet.x, bullet.y, BULLET_SIZE) {
            return None;
        }
    }
    Some(bullet)
}

fn fly(bullet: &mut Bullet) {
    match bullet.direction {
        Direction::Up => bullet.y -= BULLET_SPEED,
        Direction::Down => bullet.y += BULLET_SPEED,
        Direction::Left => bullet.x -= BULLET_SPEED,
        Direction::Right => bullet.x += BULLET_SPEED,
    }
}

fn remember_tanks(state: &mut State) {
    let crowd = Crowd::new(state.map.field(), state.tanks.clone());
    state.history.push_back(Arc::new(crowd));
    if state.history.len() > MAX_REWIND {
        state.history.pop_front();
    }
}

fn bullet_from(tank: &Tank, id: u32) -> Bullet {
    let middle = (TANK_SIZE - BULLET_SIZE) / 2;
    let far = TANK_SIZE - BULLET_SIZE;
    let (x, y) = match tank.direction {
        Direction::Up => (tank.x + middle, tank.y),
        Direction::Down => (tank.x + middle, tank.y + far),
        Direction::Left => (tank.x, tank.y + middle),
        Direction::Right => (tank.x + far, tank.y + middle),
    };
    Bullet {
        id,
        owner: tank.id,
        x,
        y,
        direction: tank.direction,
    }
}

fn move_bullets(state: &mut State) {
    for bullet in &mut state.bullets {
        fly(bullet);
    }

    let mut grid = grid_of(state.map.field(), &state.tanks);
    let bullets = std::mem::take(&mut state.bullets);
    for bullet in bullets {
        if !state.map.contains(bullet.x, bullet.y, BULLET_SIZE) {
            continue;
        }
        if let Some(victim) = struck_tank(&state.tanks, &grid, &bullet) {
            state.kill(victim, bullet.owner);
            grid = grid_of(state.map.field(), &state.tanks);
            continue;
        }
        if state.map.strike(bullet.x, bullet.y, BULLET_SIZE) {
            continue;
        }
        state.bullets.push(bullet);
    }
}

fn level() -> Vec<Tile> {
    let mut tiles = Vec::new();
    for row in LEVEL {
        for symbol in row.chars() {
            tiles.push(match symbol {
                '#' => Tile::Brick,
                '@' => Tile::Concrete,
                _ => Tile::Empty,
            });
        }
    }
    tiles
}

fn spawn_points() -> Vec<(i32, i32)> {
    let mut points = Vec::new();
    let mut y = 0;
    for row in LEVEL {
        let mut x = 0;
        for symbol in row.chars() {
            if symbol == 'S' {
                points.push((x, y));
            }
            x += TILE;
        }
        y += TILE;
    }
    points
}

fn snap(coordinate: i32) -> i32 {
    (coordinate + TILE / 2) / TILE * TILE
}

fn near_spawn(cell_x: i32, cell_y: i32) -> bool {
    let close = |cell: i32| {
        let offset = (cell - SPAWN_MARGIN).rem_euclid(SPAWN_STEP);
        offset <= 1 || offset == SPAWN_STEP - 1
    };
    close(cell_x) && close(cell_y)
}

fn struck_tank(tanks: &[Tank], grid: &Grid, bullet: &Bullet) -> Option<usize> {
    grid.within(
        bullet.x - TANK_SIZE,
        bullet.y - TANK_SIZE,
        bullet.x + BULLET_SIZE,
        bullet.y + BULLET_SIZE,
    )
    .filter(|&index| strikes(bullet, &tanks[index]))
    .min()
}

fn strikes(bullet: &Bullet, tank: &Tank) -> bool {
    tank.id != bullet.owner
        && bullet.x < tank.x + TANK_SIZE
        && tank.x < bullet.x + BULLET_SIZE
        && bullet.y < tank.y + TANK_SIZE
        && tank.y < bullet.y + BULLET_SIZE
}

fn hits_tank(tanks: &[Tank], grid: &Grid, moving: usize, x: i32, y: i32) -> bool {
    let current = &tanks[moving];
    let reach = TANK_SIZE + MAX_SHIFT;
    for index in grid.within(x - reach, y - reach, x + reach, y + reach) {
        if index == moving {
            continue;
        }
        let other = &tanks[index];
        let overlapped_before = overlaps(current.x, current.y, other.x, other.y);
        if overlaps(x, y, other.x, other.y) && !overlapped_before {
            return true;
        }
    }
    false
}

fn overlaps(ax: i32, ay: i32, bx: i32, by: i32) -> bool {
    (ax - bx).abs() < TANK_SIZE && (ay - by).abs() < TANK_SIZE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_field() -> State {
        State {
            tick: 0,
            tanks: Vec::new(),
            bullets: Vec::new(),
            next_bullet_id: 1,
            scores: BTreeMap::new(),
            respawns: BTreeMap::new(),
            history: VecDeque::new(),
            map: Map::empty(FIELD_TILES),
            spawns: vec![(0, 0), (4 * TILE, 0)],
        }
    }

    fn one_tank() -> State {
        let mut state = open_field();
        state.tanks.push(Tank {
            id: 1,
            x: 2 * TILE,
            y: 2 * TILE,
            direction: Direction::Up,
            ready_at: 0,
        });
        state
    }

    fn input(direction: Direction) -> Inputs {
        Inputs::from([(
            1,
            Input {
                direction: Some(direction),
                fire: false,
                rewind: 0,
            },
        )])
    }

    fn fire() -> Inputs {
        Inputs::from([(
            1,
            Input {
                direction: None,
                fire: true,
                rewind: 0,
            },
        )])
    }

    fn idle() -> Inputs {
        Inputs::new()
    }

    fn play(ticks: u64) -> State {
        let mut state = one_tank();
        for tick in 0..ticks {
            let direction = if tick % 2 == 0 {
                Direction::Right
            } else {
                Direction::Down
            };
            step(&mut state, &input(direction));
        }
        state
    }

    #[test]
    fn tank_moves_in_input_direction() {
        let mut state = one_tank();

        step(&mut state, &input(Direction::Right));

        assert_eq!(state.tanks[0].x, 2 * TILE + TANK_SPEED);
        assert_eq!(state.tanks[0].y, 2 * TILE);
        assert_eq!(state.tanks[0].direction, Direction::Right);
    }

    #[test]
    fn tank_without_input_stays() {
        let mut state = one_tank();

        step(&mut state, &idle());

        assert_eq!(state.tanks, one_tank().tanks);
    }

    #[test]
    fn input_moves_only_its_own_tank() {
        let mut state = open_field();
        state.add_tank(1);
        state.add_tank(2);
        let other = state.tanks[1].clone();

        step(&mut state, &input(Direction::Down));

        assert_eq!(state.tanks[1], other);
    }

    #[test]
    fn tank_stops_at_field_edge() {
        let mut state = one_tank();

        for _ in 0..1000 {
            step(&mut state, &input(Direction::Down));
        }

        assert_eq!(state.tanks[0].y, FIELD_SIZE - TANK_SIZE);
        assert_eq!(state.tanks[0].x, 2 * TILE);
    }

    #[test]
    fn blocked_tank_still_turns() {
        let mut state = one_tank();
        state.tanks[0].x = 0;

        step(&mut state, &input(Direction::Left));

        assert_eq!(state.tanks[0].x, 0);
        assert_eq!(state.tanks[0].direction, Direction::Left);
    }

    #[test]
    fn tank_stops_at_wall() {
        let mut state = one_tank();
        let wall_column = 5;
        state.map.tiles[(2 * FIELD_TILES + wall_column) as usize] = Tile::Brick;

        for _ in 0..1000 {
            step(&mut state, &input(Direction::Right));
        }

        assert_eq!(state.tanks[0].x, wall_column * TILE - TANK_SIZE);
    }

    #[test]
    fn turning_aligns_tank_to_grid() {
        let mut state = one_tank();
        state.tanks[0].x = 2 * TILE + 2;

        step(&mut state, &input(Direction::Down));

        assert_eq!(state.tanks[0].x, 2 * TILE);
        assert_eq!(state.tanks[0].y, 2 * TILE + TANK_SPEED);
    }

    #[test]
    fn tank_halfway_between_grid_lines_aligns_forward() {
        let mut state = one_tank();
        state.tanks[0].x = 2 * TILE + TILE / 2;

        step(&mut state, &input(Direction::Down));

        assert_eq!(state.tanks[0].x, 3 * TILE);
    }

    #[test]
    fn misaligned_tank_enters_gap_of_tank_width() {
        let mut state = one_tank();
        let gap_column = 4;
        let wall_row = 6;
        for column in 0..FIELD_TILES {
            if column != gap_column && column != gap_column + 1 {
                state.map.tiles[(wall_row * FIELD_TILES + column) as usize] = Tile::Concrete;
            }
        }
        state.tanks[0].x = gap_column * TILE + 2;

        for _ in 0..1000 {
            step(&mut state, &input(Direction::Down));
        }

        assert_eq!(state.tanks[0].y, FIELD_SIZE - TANK_SIZE);
    }

    #[test]
    fn tank_stops_at_other_tank() {
        let mut state = one_tank();
        state.tanks.push(Tank {
            id: 2,
            x: 5 * TILE,
            y: 2 * TILE,
            direction: Direction::Up,
            ready_at: 0,
        });

        for _ in 0..1000 {
            step(&mut state, &input(Direction::Right));
        }

        assert_eq!(state.tanks[0].x, 5 * TILE - TANK_SIZE);
        assert_eq!(state.tanks[1].x, 5 * TILE);
    }

    #[test]
    fn overlapping_tanks_can_drive_apart() {
        let mut state = one_tank();
        state.tanks.push(Tank {
            id: 2,
            x: 2 * TILE,
            y: 2 * TILE,
            direction: Direction::Up,
            ready_at: 0,
        });

        for _ in 0..20 {
            step(&mut state, &input(Direction::Right));
        }

        assert_eq!(state.tanks[0].x, 2 * TILE + 20 * TANK_SPEED);
    }

    #[test]
    fn tank_fires_bullet_from_its_front() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Down;

        step(&mut state, &fire());

        let middle = (TANK_SIZE - BULLET_SIZE) / 2;
        let front = TANK_SIZE - BULLET_SIZE;
        assert_eq!(state.bullets.len(), 1);
        assert_eq!(state.bullets[0].owner, 1);
        assert_eq!(state.bullets[0].direction, Direction::Down);
        assert_eq!(state.bullets[0].x, 2 * TILE + middle);
        assert_eq!(state.bullets[0].y, 2 * TILE + front + BULLET_SPEED);
    }

    #[test]
    fn bullet_flies_straight() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;
        step(&mut state, &fire());
        let start = state.bullets[0].clone();

        for _ in 0..5 {
            step(&mut state, &idle());
        }

        assert_eq!(state.bullets[0].x, start.x + 5 * BULLET_SPEED);
        assert_eq!(state.bullets[0].y, start.y);
    }

    #[test]
    fn every_bullet_gets_its_own_id() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;

        for _ in 0..=RELOAD_TICKS {
            step(&mut state, &fire());
        }

        assert_eq!(state.bullets[0].id, 1);
        assert_eq!(state.bullets[1].id, 2);
    }

    #[test]
    fn tank_cannot_fire_while_reloading() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;

        for _ in 0..RELOAD_TICKS {
            step(&mut state, &fire());
        }

        assert_eq!(state.bullets.len(), 1);
    }

    #[test]
    fn tank_fires_again_after_reload() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;

        for _ in 0..=RELOAD_TICKS {
            step(&mut state, &fire());
        }

        assert_eq!(state.bullets.len(), 2);
    }

    #[test]
    fn tank_next_to_wall_does_not_fire_faster() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;
        let wall_column = (2 * TILE + TANK_SIZE) / TILE;
        state.map.tiles[(2 * FIELD_TILES + wall_column) as usize] = Tile::Concrete;

        for _ in 0..RELOAD_TICKS {
            step(&mut state, &fire());
        }

        assert!(state.bullets.is_empty());
        assert_eq!(state.tanks[0].ready_at, RELOAD_TICKS);
    }

    #[test]
    fn bullet_disappears_at_field_edge() {
        let mut state = one_tank();
        step(&mut state, &fire());

        for _ in 0..10 {
            step(&mut state, &idle());
        }

        assert!(state.bullets.is_empty());
    }

    #[test]
    fn bullet_disappears_at_wall() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;
        let wall = (2 * FIELD_TILES + 10) as usize;
        state.map.tiles[wall] = Tile::Concrete;
        step(&mut state, &fire());

        for _ in 0..10 {
            step(&mut state, &idle());
        }

        assert!(state.bullets.is_empty());
        assert_eq!(state.map.tiles[wall], Tile::Concrete);
    }

    #[test]
    fn bullet_destroys_brick() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;
        let wall = (2 * FIELD_TILES + 10) as usize;
        state.map.tiles[wall] = Tile::Brick;
        step(&mut state, &fire());

        for _ in 0..10 {
            step(&mut state, &idle());
        }

        assert!(state.bullets.is_empty());
        assert_eq!(state.map.tiles[wall], Tile::Empty);
    }

    #[test]
    fn bullet_destroys_every_brick_it_touches() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;
        let upper = (2 * FIELD_TILES + 10) as usize;
        let lower = (3 * FIELD_TILES + 10) as usize;
        state.map.tiles[upper] = Tile::Brick;
        state.map.tiles[lower] = Tile::Brick;
        step(&mut state, &fire());

        for _ in 0..10 {
            step(&mut state, &idle());
        }

        assert_eq!(state.map.tiles[upper], Tile::Empty);
        assert_eq!(state.map.tiles[lower], Tile::Empty);
    }

    #[test]
    fn bullet_stops_at_the_first_brick() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;
        let near = (2 * FIELD_TILES + 10) as usize;
        let far = (2 * FIELD_TILES + 11) as usize;
        state.map.tiles[near] = Tile::Brick;
        state.map.tiles[far] = Tile::Brick;
        step(&mut state, &fire());

        for _ in 0..10 {
            step(&mut state, &idle());
        }

        assert_eq!(state.map.tiles[near], Tile::Empty);
        assert_eq!(state.map.tiles[far], Tile::Brick);
    }

    fn duel() -> State {
        let mut state = open_field();
        state.add_tank(1);
        state.add_tank(2);
        state.tanks[0].x = 2 * TILE;
        state.tanks[0].y = 6 * TILE;
        state.tanks[0].direction = Direction::Right;
        state.tanks[1].x = 10 * TILE;
        state.tanks[1].y = 6 * TILE;
        state
    }

    fn shoot_until_hit(state: &mut State) {
        step(state, &fire());
        while state.tanks.len() == 2 {
            step(state, &idle());
        }
    }

    #[test]
    fn hit_tank_disappears_and_shooter_scores() {
        let mut state = duel();

        shoot_until_hit(&mut state);

        assert!(state.bullets.is_empty());
        assert_eq!(state.tanks.len(), 1);
        assert_eq!(state.tanks[0].id, 1);
        assert_eq!(state.scores[&1], 1);
        assert_eq!(state.scores[&2], 0);
    }

    #[test]
    fn hit_tank_stays_away_during_respawn_time() {
        let mut state = duel();
        shoot_until_hit(&mut state);

        for _ in 0..RESPAWN_TICKS - 1 {
            step(&mut state, &idle());
        }

        assert_eq!(state.tanks.len(), 1);
    }

    #[test]
    fn hit_tank_returns_at_spawn_point_with_its_score() {
        let mut state = duel();
        state.scores.insert(2, 5);
        shoot_until_hit(&mut state);

        for _ in 0..RESPAWN_TICKS {
            step(&mut state, &idle());
        }

        assert_eq!(state.tanks.len(), 2);
        assert_eq!(state.tanks[1].id, 2);
        assert!(state.spawns.contains(&(state.tanks[1].x, state.tanks[1].y)));
        assert_eq!(state.scores[&2], 5);
    }

    #[test]
    fn player_who_left_does_not_return() {
        let mut state = duel();
        shoot_until_hit(&mut state);

        state.remove_tank(2);
        for _ in 0..RESPAWN_TICKS + 5 {
            step(&mut state, &idle());
        }

        assert_eq!(state.tanks.len(), 1);
        assert!(!state.scores.contains_key(&2));
    }

    #[test]
    fn bullet_does_not_hit_its_owner() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;

        step(&mut state, &fire());

        assert_eq!(state.bullets.len(), 1);
        assert_eq!((state.tanks[0].x, state.tanks[0].y), (2 * TILE, 2 * TILE));
    }

    #[test]
    fn bullet_passes_by_tank_on_another_row() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;
        state.tanks.push(Tank {
            id: 2,
            x: 10 * TILE,
            y: 6 * TILE,
            direction: Direction::Left,
            ready_at: 0,
        });
        step(&mut state, &fire());

        for _ in 0..10 {
            step(&mut state, &idle());
        }

        assert_eq!(state.bullets.len(), 1);
        assert_eq!((state.tanks[1].x, state.tanks[1].y), (10 * TILE, 6 * TILE));
    }

    #[test]
    fn bullet_is_still_flying_where_there_is_no_wall() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;
        step(&mut state, &fire());

        for _ in 0..10 {
            step(&mut state, &idle());
        }

        assert_eq!(state.bullets.len(), 1);
    }

    #[test]
    fn tank_fires_where_it_turned_in_the_same_tick() {
        let mut state = one_tank();
        let inputs = Inputs::from([(
            1,
            Input {
                direction: Some(Direction::Right),
                fire: true,
                rewind: 0,
            },
        )]);

        step(&mut state, &inputs);

        assert_eq!(state.bullets[0].direction, Direction::Right);
    }

    #[test]
    fn leaving_tank_takes_its_bullet() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;
        step(&mut state, &fire());

        state.remove_tank(1);

        assert!(state.bullets.is_empty());
    }

    fn crossing() -> State {
        let mut state = open_field();
        state.add_tank(1);
        state.add_tank(2);
        state.tanks[0].x = 2 * TILE;
        state.tanks[0].y = 6 * TILE;
        state.tanks[0].direction = Direction::Right;
        state.tanks[1].x = 6 * TILE;
        state.tanks[1].y = 6 * TILE;

        let target_drives_away = Inputs::from([(
            2,
            Input {
                direction: Some(Direction::Down),
                fire: false,
                rewind: 0,
            },
        )]);
        for _ in 0..MAX_REWIND {
            step(&mut state, &target_drives_away);
        }
        state
    }

    fn shot(rewind: u32) -> Inputs {
        Inputs::from([(
            1,
            Input {
                direction: None,
                fire: true,
                rewind,
            },
        )])
    }

    #[test]
    fn history_keeps_last_ticks_only() {
        let mut state = one_tank();

        for _ in 0..3 * MAX_REWIND {
            step(&mut state, &idle());
        }

        assert_eq!(state.history.len(), MAX_REWIND);
    }

    #[test]
    fn plain_shot_misses_target_that_has_left_the_line() {
        let mut state = crossing();

        step(&mut state, &shot(0));
        for _ in 0..10 {
            step(&mut state, &idle());
        }

        assert_eq!(state.tanks.len(), 2);
        assert_eq!(state.scores[&1], 0);
    }

    #[test]
    fn rewound_shot_hits_target_where_shooter_saw_it() {
        let mut state = crossing();

        step(&mut state, &shot(MAX_REWIND as u32));

        assert_eq!(state.tanks.len(), 1);
        assert_eq!(state.tanks[0].id, 1);
        assert_eq!(state.scores[&1], 1);
        assert!(state.bullets.is_empty());
    }

    #[test]
    fn rewound_bullet_that_hits_nothing_starts_further_ahead() {
        let mut plain = one_tank();
        plain.tanks[0].direction = Direction::Right;
        let mut rewound = plain.clone();
        for _ in 0..MAX_REWIND {
            step(&mut plain, &idle());
            step(&mut rewound, &idle());
        }

        step(&mut plain, &shot(0));
        step(&mut rewound, &shot(3));

        assert_eq!(rewound.bullets[0].x, plain.bullets[0].x + 3 * BULLET_SPEED);
    }

    #[test]
    fn rewind_is_capped() {
        let mut capped = one_tank();
        capped.tanks[0].direction = Direction::Right;
        let mut wild = capped.clone();
        for _ in 0..3 * MAX_REWIND {
            step(&mut capped, &idle());
            step(&mut wild, &idle());
        }

        step(&mut capped, &shot(MAX_REWIND as u32));
        step(&mut wild, &shot(1_000_000));

        assert_eq!(wild.bullets, capped.bullets);
    }

    #[test]
    fn rewind_without_history_is_a_plain_shot() {
        let mut plain = one_tank();
        plain.tanks[0].direction = Direction::Right;
        let mut rewound = plain.clone();

        step(&mut plain, &shot(0));
        step(&mut rewound, &shot(5));

        assert_eq!(rewound.bullets, plain.bullets);
    }

    #[test]
    fn rewound_shot_stops_at_a_wall() {
        let mut state = one_tank();
        state.tanks[0].direction = Direction::Right;
        let wall = (2 * FIELD_TILES + 6) as usize;
        state.map.tiles[wall] = Tile::Brick;
        for _ in 0..MAX_REWIND {
            step(&mut state, &idle());
        }

        step(&mut state, &shot(MAX_REWIND as u32));

        assert!(state.bullets.is_empty());
        assert_eq!(state.map.tiles[wall], Tile::Empty);
    }

    fn scattered(rng: &mut Rng, field: i32, count: u32) -> Vec<Tank> {
        (1..=count)
            .map(|id| Tank {
                id,
                x: rng.below(field - TANK_SIZE + 1),
                y: rng.below(field - TANK_SIZE + 1),
                direction: Direction::Up,
                ready_at: 0,
            })
            .collect()
    }

    #[test]
    fn grid_finds_the_same_struck_tank_as_a_full_scan() {
        let mut rng = Rng::new(5);
        let field = 64 * TILE;
        let mut hits = 0;
        for _ in 0..300 {
            let tanks = scattered(&mut rng, field, 80);
            let grid = grid_of(field, &tanks);
            let bullet = Bullet {
                id: 1,
                owner: 3,
                x: rng.below(field - BULLET_SIZE + 1),
                y: rng.below(field - BULLET_SIZE + 1),
                direction: Direction::Up,
            };

            let expected = tanks.iter().position(|tank| strikes(&bullet, tank));

            assert_eq!(struck_tank(&tanks, &grid, &bullet), expected);
            hits += usize::from(expected.is_some());
        }
        assert!(hits > 10);
    }

    #[test]
    fn grid_stays_right_after_tanks_have_moved_within_the_tick() {
        let mut rng = Rng::new(6);
        let field = 64 * TILE;
        let mut hits = 0;
        for _ in 0..300 {
            let mut tanks = scattered(&mut rng, field, 80);
            let grid = grid_of(field, &tanks);
            for tank in &mut tanks {
                tank.x += rng.below(2 * MAX_SHIFT + 1) - MAX_SHIFT;
                tank.y += rng.below(2 * MAX_SHIFT + 1) - MAX_SHIFT;
            }
            let moving = rng.below(80) as usize;
            let (x, y) = (tanks[moving].x + TANK_SPEED, tanks[moving].y);

            let expected = tanks.iter().enumerate().any(|(index, other)| {
                index != moving
                    && overlaps(x, y, other.x, other.y)
                    && !overlaps(tanks[moving].x, tanks[moving].y, other.x, other.y)
            });

            assert_eq!(hits_tank(&tanks, &grid, moving, x, y), expected);
            hits += usize::from(expected);
        }
        assert!(hits > 3);
    }

    #[test]
    fn same_seed_gives_the_same_world() {
        assert_eq!(State::generated(7, 64), State::generated(7, 64));
    }

    #[test]
    fn different_seeds_give_different_worlds() {
        assert_ne!(State::generated(7, 64).map, State::generated(8, 64).map);
    }

    #[test]
    fn generated_world_has_the_requested_size() {
        let state = State::generated(7, 64);

        assert_eq!(state.map.size, 64);
        assert_eq!(state.map.tiles.len(), 64 * 64);
    }

    #[test]
    fn generated_world_has_both_kinds_of_walls() {
        let state = State::generated(7, 64);

        assert!(state.map.tiles.contains(&Tile::Brick));
        assert!(state.map.tiles.contains(&Tile::Concrete));
    }

    #[test]
    fn generated_spawns_have_free_room_around() {
        let state = State::generated(7, 64);

        assert_eq!(state.spawns.len(), 8 * 8);
        for &(x, y) in &state.spawns {
            let room = 3 * TANK_SIZE;
            let left = (x - TANK_SIZE).max(0);
            let top = (y - TANK_SIZE).max(0);
            assert!(!state.map.hits_wall(left, top, room));
        }
    }

    #[test]
    fn tank_drives_across_a_world_wider_than_the_classic_field() {
        let size = 4 * FIELD_TILES;
        let mut state = State::with_map(Map::empty(size), vec![(0, 0)]);
        state.add_tank(1);

        for _ in 0..1000 {
            step(&mut state, &input(Direction::Right));
        }

        assert_eq!(state.tanks[0].x, size * TILE - TANK_SIZE);
    }

    #[test]
    fn level_fills_the_whole_field() {
        assert_eq!(level().len(), (FIELD_TILES * FIELD_TILES) as usize);
    }

    #[test]
    fn level_has_six_spawn_points() {
        assert_eq!(State::default().spawns.len(), 6);
    }

    fn apart(a: (i32, i32), b: (i32, i32)) -> i32 {
        (a.0 - b.0).abs().max((a.1 - b.1).abs())
    }

    #[test]
    fn tanks_take_different_spawns_while_there_are_free_ones() {
        let mut state = State::default();
        for id in 1..=6 {
            state.add_tank(id);
        }

        for tank in &state.tanks {
            assert!(state.spawns.contains(&(tank.x, tank.y)));
            let same = state
                .tanks
                .iter()
                .filter(|other| (other.x, other.y) == (tank.x, tank.y));
            assert_eq!(same.count(), 1);
        }
    }

    #[test]
    fn tanks_share_spawn_only_when_all_are_busy() {
        let mut state = State::default();
        for id in 1..=7 {
            state.add_tank(id);
        }

        let last = &state.tanks[6];
        assert!(state.spawns.contains(&(last.x, last.y)));
    }

    #[test]
    fn newcomer_appears_out_of_reach_of_others_when_the_world_has_room() {
        for seed in 1..=20 {
            let mut state = State::generated(seed, 128);
            for id in 1..=10 {
                state.add_tank(id);
                let newcomer = &state.tanks[state.tanks.len() - 1];
                for other in &state.tanks[..state.tanks.len() - 1] {
                    let distance = apart((newcomer.x, newcomer.y), (other.x, other.y));
                    assert!(
                        distance >= SAFE_DISTANCE,
                        "seed {seed}, tank {id}: {distance}"
                    );
                }
            }
        }
    }

    #[test]
    fn newcomer_takes_the_farthest_spawn_when_none_is_safe() {
        let spawns = vec![(0, 0), (64, 0), (96, 0), (160, 0)];
        let mut state = State::with_map(Map::empty(64), spawns);
        state.tanks.push(Tank {
            id: 1,
            x: 0,
            y: 0,
            direction: Direction::Up,
            ready_at: 0,
        });

        state.add_tank(2);

        assert_eq!((state.tanks[1].x, state.tanks[1].y), (160, 0));
    }

    #[test]
    fn spawn_is_the_same_for_the_same_player_and_tick() {
        let spawned = |tick| {
            let mut state = State::generated(3, 128);
            state.tick = tick;
            state.add_tank(5);
            (state.tanks[0].x, state.tanks[0].y)
        };

        assert_eq!(spawned(10), spawned(10));
        assert!((11..30).any(|tick| spawned(tick) != spawned(10)));
    }

    #[test]
    fn tanks_appear_on_free_tiles() {
        let mut state = State::default();

        for id in 0..12 {
            state.add_tank(id);
        }

        for tank in &state.tanks {
            assert!(!state.map.hits_wall(tank.x, tank.y, TANK_SIZE));
        }
    }

    #[test]
    fn tick_grows_by_one() {
        let mut state = one_tank();

        step(&mut state, &idle());

        assert_eq!(state.tick, 1);
    }

    #[test]
    fn same_inputs_give_same_state() {
        assert_eq!(play(100), play(100));
    }

    #[test]
    fn added_tank_appears() {
        let mut state = open_field();

        state.add_tank(7);

        assert_eq!(state.tanks.len(), 1);
        assert_eq!(state.tanks[0].id, 7);
        assert_eq!(state.scores[&7], 0);
    }

    #[test]
    fn removed_tank_disappears() {
        let mut state = open_field();
        state.add_tank(7);
        state.add_tank(8);

        state.remove_tank(7);

        assert_eq!(state.tanks.len(), 1);
        assert_eq!(state.tanks[0].id, 8);
    }
}
