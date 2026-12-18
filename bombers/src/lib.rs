use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crustank_core::{BODY_SIZE, Direction, Inputs, Map, Rng, TICK_RATE, Tile, pick_spawn};

pub const CELL: i32 = BODY_SIZE;
pub const FUSE_TICKS: u64 = TICK_RATE * 5 / 2;
pub const BLAST_TICKS: u64 = TICK_RATE / 2;
pub const RESPAWN_TICKS: u64 = 2 * TICK_RATE;
pub const REGROW_TICKS: u64 = 20 * TICK_RATE;
pub const FIRST_KIT: Kit = Kit {
    bombs: 1,
    range: 2,
    speed: 2,
};
pub const BEST_KIT: Kit = Kit {
    bombs: 6,
    range: 8,
    speed: 4,
};

const REGROW_PAUSE: u64 = 2 * TICK_RATE;
const REGROW_DISTANCE: i32 = 2 * CELL;
const SPAWN_STEP: i32 = 6;
const SAFE_DISTANCE: i32 = 7 * CELL;
const BRICK_PERCENT: i32 = 45;
const BRICKS_PER_ITEM: i32 = 3;

pub type Cell = (i32, i32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kit {
    pub bombs: u32,
    pub range: i32,
    pub speed: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bomber {
    pub id: u32,
    pub x: i32,
    pub y: i32,
    pub direction: Direction,
    pub kit: Kit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bomb {
    pub id: u32,
    pub owner: u32,
    pub cell: Cell,
    pub range: i32,
    pub explodes_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blast {
    pub id: u32,
    pub owner: u32,
    pub cell: Cell,
    pub arms: [i32; 4],
    pub ends_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upgrade {
    Bomb,
    Range,
    Speed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: u32,
    pub cell: Cell,
    pub upgrade: Upgrade,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub tick: u64,
    pub bombers: Vec<Bomber>,
    pub bombs: Vec<Bomb>,
    pub blasts: Vec<Blast>,
    pub items: Vec<Item>,
    pub scores: BTreeMap<u32, u32>,
    pub respawns: BTreeMap<u32, u64>,
    pub regrowth: BTreeSet<(u64, Cell)>,
    pub map: Map,
    pub spawns: Vec<(i32, i32)>,
    next_id: u32,
    rng: Rng,
}

impl Kit {
    pub fn upgrade(&mut self, upgrade: Upgrade) {
        match upgrade {
            Upgrade::Bomb => self.bombs = (self.bombs + 1).min(BEST_KIT.bombs),
            Upgrade::Range => self.range = (self.range + 1).min(BEST_KIT.range),
            Upgrade::Speed => self.speed = (self.speed + 1).min(BEST_KIT.speed),
        }
    }
}

impl Bomber {
    pub fn cell(&self) -> Cell {
        (
            (self.x + CELL / 2).div_euclid(CELL),
            (self.y + CELL / 2).div_euclid(CELL),
        )
    }

    pub fn walk(&mut self, direction: Direction, is_free: impl Fn(Cell) -> bool) {
        self.direction = direction;
        for _ in 0..self.kit.speed {
            if !self.creep(direction, &is_free) {
                return;
            }
        }
    }

    fn creep(&mut self, direction: Direction, is_free: &impl Fn(Cell) -> bool) -> bool {
        let shift = direction.shift();
        let ahead = |cell: Cell| (cell.0 + shift.0, cell.1 + shift.1);
        let near = (self.x.div_euclid(CELL), self.y.div_euclid(CELL));
        let past = (self.x.rem_euclid(CELL), self.y.rem_euclid(CELL));
        let (aside, along) = if shift.0 == 0 { past } else { (past.1, past.0) };

        if aside == 0 {
            if along == 0 && !is_free(ahead(near)) {
                return false;
            }
            self.x += shift.0;
            self.y += shift.1;
            return true;
        }

        let far = (near.0 + shift.1.abs(), near.1 + shift.0.abs());
        let choices = if aside * 2 >= CELL {
            [(far, 1), (near, -1)]
        } else {
            [(near, -1), (far, 1)]
        };
        let Some((_, side)) = choices.into_iter().find(|&(cell, _)| is_free(ahead(cell))) else {
            return false;
        };
        self.x += side * shift.1.abs();
        self.y += side * shift.0.abs();
        true
    }
}

impl Blast {
    pub fn of(id: u32, bomb: &Bomb, tile: impl Fn(Cell) -> Option<Tile>, ends_at: u64) -> Self {
        let mut arms = [0; 4];
        for (arm, direction) in arms.iter_mut().zip(Direction::ALL) {
            while *arm < bomb.range {
                match tile(reach(bomb.cell, direction, *arm + 1)) {
                    Some(Tile::Empty) => *arm += 1,
                    Some(Tile::Brick) => {
                        *arm += 1;
                        break;
                    }
                    Some(Tile::Concrete) | None => break,
                }
            }
        }
        Self {
            id,
            owner: bomb.owner,
            cell: bomb.cell,
            arms,
            ends_at,
        }
    }

    pub fn cells(&self) -> impl Iterator<Item = Cell> {
        let center = self.cell;
        let arms = Direction::ALL.into_iter().zip(self.arms);
        let flames = arms.flat_map(move |(direction, arm)| {
            (1..=arm).map(move |distance| reach(center, direction, distance))
        });
        std::iter::once(center).chain(flames)
    }

    pub fn covers(&self, cell: Cell) -> bool {
        let [up, down, left, right] = self.arms;
        let (x, y) = (cell.0 - self.cell.0, cell.1 - self.cell.1);
        (x == 0 && (-up..=down).contains(&y)) || (y == 0 && (-left..=right).contains(&x))
    }
}

impl State {
    pub fn with_map(map: Map, spawns: Vec<(i32, i32)>, seed: u64) -> Self {
        Self {
            tick: 0,
            bombers: Vec::new(),
            bombs: Vec::new(),
            blasts: Vec::new(),
            items: Vec::new(),
            scores: BTreeMap::new(),
            respawns: BTreeMap::new(),
            regrowth: BTreeSet::new(),
            map,
            spawns,
            next_id: 1,
            rng: Rng::new(seed),
        }
    }

    pub fn generated(seed: u64, size: i32) -> Self {
        let mut rng = Rng::new(seed);
        let mut map = Map::empty(size);
        let cells = map.cells();

        let mut spawns = Vec::new();
        for y in (0..cells).step_by(SPAWN_STEP as usize) {
            for x in (0..cells).step_by(SPAWN_STEP as usize) {
                spawns.push((x * CELL, y * CELL));
            }
        }
        for y in 0..cells {
            for x in 0..cells {
                let is_pillar = x % 2 == 1 && y % 2 == 1 && x < cells - 1 && y < cells - 1;
                if is_pillar {
                    map.fill_cell(x, y, Tile::Concrete);
                } else if !is_near_spawn(x, y) && rng.below(100) < BRICK_PERCENT {
                    map.fill_cell(x, y, Tile::Brick);
                }
            }
        }
        Self::with_map(map, spawns, rng.next_u64())
    }

    pub fn start_over(&mut self, map: Map) {
        let players = std::mem::take(&mut self.scores);
        self.bombers.clear();
        self.bombs.clear();
        self.blasts.clear();
        self.items.clear();
        self.respawns.clear();
        self.regrowth.clear();
        self.map = map;
        for id in players.into_keys() {
            self.add_bomber(id);
        }
    }

    pub fn add_bomber(&mut self, id: u32) {
        self.scores.insert(id, 0);
        self.spawn(id);
    }

    pub fn remove_bomber(&mut self, id: u32) {
        self.bombers.retain(|bomber| bomber.id != id);
        self.scores.remove(&id);
        self.respawns.remove(&id);
    }

    fn spawn(&mut self, id: u32) {
        let seed = self.tick << 32 | u64::from(id);
        let (x, y) = pick_spawn(&self.spawns, seed, SAFE_DISTANCE, |spawn| {
            self.distance_to_danger(spawn)
        });
        self.bombers.push(Bomber {
            id,
            x,
            y,
            direction: Direction::Down,
            kit: FIRST_KIT,
        });
    }

    fn distance_to_danger(&self, (x, y): (i32, i32)) -> i32 {
        let place = |cell: Cell| (cell.0 * CELL, cell.1 * CELL);
        let bombers = self.bombers.iter().map(|bomber| (bomber.x, bomber.y));
        let bombs = self.bombs.iter().map(|bomb| place(bomb.cell));
        let blasts = self.blasts.iter().map(|blast| place(blast.cell));
        bombers
            .chain(bombs)
            .chain(blasts)
            .map(|(other_x, other_y)| (other_x - x).abs().max((other_y - y).abs()))
            .min()
            .unwrap_or(i32::MAX)
    }

    fn fresh_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id - 1
    }
}

pub fn step(state: &mut State, inputs: &Inputs) {
    let tick = state.tick;
    state.blasts.retain(|blast| blast.ends_at > tick);
    respawn_bombers(state);
    regrow_bricks(state);
    move_bombers(state, inputs);
    place_bombs(state, inputs);
    take_items(state);
    explode_bombs(state);
    burn_bombers(state);
    state.tick += 1;
}

fn respawn_bombers(state: &mut State) {
    let tick = state.tick;
    let due: Vec<u32> = state
        .respawns
        .extract_if(.., |_, at| *at <= tick)
        .map(|(id, _)| id)
        .collect();
    for id in due {
        state.spawn(id);
    }
}

fn regrow_bricks(state: &mut State) {
    while let Some(&(at, cell)) = state.regrowth.first()
        && at <= state.tick
    {
        state.regrowth.pop_first();
        let place = (cell.0 * CELL, cell.1 * CELL);
        let is_burning = state.blasts.iter().any(|blast| blast.covers(cell));
        if is_burning || state.distance_to_danger(place) < REGROW_DISTANCE {
            state.regrowth.insert((state.tick + REGROW_PAUSE, cell));
            continue;
        }
        state.map.fill_cell(cell.0, cell.1, Tile::Brick);
        state.items.retain(|item| item.cell != cell);
    }
}

fn move_bombers(state: &mut State, inputs: &Inputs) {
    let bombs: BTreeSet<Cell> = state.bombs.iter().map(|bomb| bomb.cell).collect();
    let is_free = |cell: Cell| is_free(&state.map, &bombs, cell);
    for bomber in &mut state.bombers {
        if let Some(direction) = inputs.get(&bomber.id).and_then(|input| input.direction) {
            bomber.walk(direction, is_free);
        }
    }
}

pub fn is_free(map: &Map, bombs: &BTreeSet<Cell>, cell: Cell) -> bool {
    map.cell(cell.0, cell.1) == Some(Tile::Empty) && !bombs.contains(&cell)
}

fn place_bombs(state: &mut State, inputs: &Inputs) {
    let mut taken: BTreeSet<Cell> = state.bombs.iter().map(|bomb| bomb.cell).collect();
    for index in 0..state.bombers.len() {
        let bomber = &state.bombers[index];
        let (owner, cell, kit) = (bomber.id, bomber.cell(), bomber.kit);
        if !inputs.get(&owner).is_some_and(|input| input.fire) {
            continue;
        }
        let placed = state.bombs.iter().filter(|bomb| bomb.owner == owner);
        if placed.count() < kit.bombs as usize && taken.insert(cell) {
            let id = state.fresh_id();
            state.bombs.push(Bomb {
                id,
                owner,
                cell,
                range: kit.range,
                explodes_at: state.tick + FUSE_TICKS,
            });
        }
    }
}

fn take_items(state: &mut State) {
    if state.items.is_empty() {
        return;
    }
    for bomber in &mut state.bombers {
        let cell = bomber.cell();
        state.items.retain(|item| {
            let is_taken = item.cell == cell;
            if is_taken {
                bomber.kit.upgrade(item.upgrade);
            }
            !is_taken
        });
    }
}

fn explode_bombs(state: &mut State) {
    let tick = state.tick;
    let mut lit: VecDeque<Bomb> = state
        .bombs
        .extract_if(.., |bomb| bomb.explodes_at <= tick)
        .collect();
    let mut burning = BTreeSet::new();
    while let Some(bomb) = lit.pop_front() {
        let id = state.fresh_id();
        let tile = |cell: Cell| state.map.cell(cell.0, cell.1);
        let blast = Blast::of(id, &bomb, tile, tick + BLAST_TICKS);
        lit.extend(state.bombs.extract_if(.., |other| blast.covers(other.cell)));
        burning.extend(blast.cells());
        state.blasts.push(blast);
    }

    state.items.retain(|item| !burning.contains(&item.cell));
    for cell in burning {
        if state.map.cell(cell.0, cell.1) != Some(Tile::Brick) {
            continue;
        }
        state.map.fill_cell(cell.0, cell.1, Tile::Empty);
        state.regrowth.insert((tick + REGROW_TICKS, cell));
        if state.rng.below(BRICKS_PER_ITEM) == 0 {
            let upgrade = match state.rng.below(3) {
                0 => Upgrade::Bomb,
                1 => Upgrade::Range,
                _ => Upgrade::Speed,
            };
            let id = state.fresh_id();
            state.items.push(Item { id, cell, upgrade });
        }
    }
}

fn burn_bombers(state: &mut State) {
    if state.blasts.is_empty() {
        return;
    }
    for index in (0..state.bombers.len()).rev() {
        let bomber = &state.bombers[index];
        let (id, cell) = (bomber.id, bomber.cell());
        let mut flames = state.blasts.iter().filter(|blast| blast.covers(cell));
        let Some(first) = flames.next() else {
            continue;
        };
        let killer = std::iter::once(first)
            .chain(flames)
            .map(|blast| blast.owner)
            .find(|&owner| owner != id);
        state.bombers.remove(index);
        state.respawns.insert(id, state.tick + RESPAWN_TICKS);
        if let Some(score) = killer.and_then(|killer| state.scores.get_mut(&killer)) {
            *score += 1;
        }
    }
}

pub fn reach(from: Cell, direction: Direction, distance: i32) -> Cell {
    let (x, y) = direction.shift();
    (from.0 + x * distance, from.1 + y * distance)
}

fn is_near_spawn(x: i32, y: i32) -> bool {
    let away = |cell: i32| {
        let past = cell % SPAWN_STEP;
        past.min(SPAWN_STEP - past)
    };
    away(x) + away(y) <= 1
}

#[cfg(test)]
mod tests {
    use crustank_core::Input;

    use super::*;

    const ME: u32 = 1;
    const RIVAL: u32 = 2;

    fn maze(rows: &[&str]) -> State {
        let mut map = Map::empty(2 * rows.len() as i32);
        for (y, row) in rows.iter().enumerate() {
            for (x, symbol) in row.chars().enumerate() {
                let tile = match symbol {
                    '#' => Tile::Concrete,
                    '+' => Tile::Brick,
                    _ => Tile::Empty,
                };
                map.fill_cell(x as i32, y as i32, tile);
            }
        }
        State::with_map(map, vec![(0, 0)], 1)
    }

    fn put(state: &mut State, id: u32, cell: Cell) {
        state.scores.insert(id, 0);
        state.bombers.push(Bomber {
            id,
            x: cell.0 * CELL,
            y: cell.1 * CELL,
            direction: Direction::Down,
            kit: FIRST_KIT,
        });
    }

    fn with_me(rows: &[&str], cell: Cell) -> State {
        let mut state = maze(rows);
        put(&mut state, ME, cell);
        state
    }

    fn inputs(id: u32, direction: Option<Direction>, fire: bool) -> Inputs {
        let input = Input {
            direction,
            fire,
            rewind: 0,
        };
        Inputs::from([(id, input)])
    }

    fn walk(state: &mut State, id: u32, direction: Direction, ticks: u64) {
        for _ in 0..ticks {
            step(state, &inputs(id, Some(direction), false));
        }
    }

    fn drop_bomb(state: &mut State, id: u32) {
        step(state, &inputs(id, None, true));
    }

    fn wait(state: &mut State, ticks: u64) {
        for _ in 0..ticks {
            step(state, &Inputs::new());
        }
    }

    fn me(state: &State) -> &Bomber {
        state.bombers.iter().find(|one| one.id == ME).unwrap()
    }

    const OPEN: [&str; 5] = [".....", ".#.#.", ".....", ".#.#.", "....."];

    #[test]
    fn bomber_walks_until_something_is_in_the_way() {
        let mut state = with_me(&["..+..", ".#.#.", ".....", ".#.#.", "....."], (0, 0));

        walk(&mut state, ME, Direction::Right, 1);
        assert_eq!((me(&state).x, me(&state).y), (FIRST_KIT.speed, 0));

        walk(&mut state, ME, Direction::Right, 60);
        assert_eq!((me(&state).x, me(&state).y), (CELL, 0));

        walk(&mut state, ME, Direction::Down, 60);
        assert_eq!((me(&state).x, me(&state).y), (CELL, 0));
        assert_eq!(me(&state).direction, Direction::Down);

        walk(&mut state, ME, Direction::Up, 60);
        assert_eq!((me(&state).x, me(&state).y), (CELL, 0));
    }

    #[test]
    fn turning_slides_into_the_open_corridor_on_either_side() {
        for start in [
            CELL / 4,
            CELL - CELL / 4,
            CELL + CELL / 4,
            2 * CELL - CELL / 4,
        ] {
            let mut state = with_me(&OPEN, (0, 0));
            state.bombers[0].x = start;
            let corridor = if start < CELL { 0 } else { 2 * CELL };

            walk(&mut state, ME, Direction::Down, 10);

            assert_eq!(me(&state).x, corridor, "from {start}");
            assert!(me(&state).y > 0, "from {start}");
        }
    }

    #[test]
    fn turning_between_two_open_corridors_takes_the_nearer_one() {
        for (start, end) in [(6, 0), (10, CELL)] {
            let mut state = with_me(&["..", ".."], (0, 0));
            state.bombers[0].x = start;

            walk(&mut state, ME, Direction::Down, 8);

            assert_eq!(me(&state).x, end);
        }
    }

    #[test]
    fn turning_never_leaves_the_cell_the_bomber_is_in() {
        for start in 1..CELL {
            let mut state = with_me(&["...", "...", "..."], (0, 0));
            state.bombers[0].x = start;
            let column = me(&state).cell().0;

            for _ in 0..20 {
                walk(&mut state, ME, Direction::Down, 1);
                assert_eq!(me(&state).cell().0, column, "from {start}");
            }
            assert_eq!(me(&state).x, column * CELL);
        }
    }

    #[test]
    fn bomber_never_gets_into_a_wall_and_stays_in_a_corridor() {
        for speed in FIRST_KIT.speed..=BEST_KIT.speed {
            let mut state = State::generated(speed as u64, 64);
            state.add_bomber(ME);
            let mut rng = Rng::new(speed as u64);
            let mut direction = Direction::Up;
            for _ in 0..5000 {
                if rng.below(6) == 0 {
                    direction = Direction::ALL[rng.below(4) as usize];
                }
                state.bombers[0].kit.speed = speed;
                step(&mut state, &inputs(ME, Some(direction), false));

                let bomber = me(&state);
                assert!(state.map.contains(bomber.x, bomber.y, CELL));
                assert!(!state.map.hits_wall(bomber.x, bomber.y, CELL));
                assert!(bomber.x % CELL == 0 || bomber.y % CELL == 0);
            }
        }
    }

    #[test]
    fn bomb_lies_in_the_cell_of_the_bomber_and_the_kit_limits_their_number() {
        let mut state = with_me(&OPEN, (0, 0));
        state.bombers[0].x = CELL / 2 + 1;

        drop_bomb(&mut state, ME);
        drop_bomb(&mut state, ME);
        assert_eq!(state.bombs.len(), 1);
        assert_eq!(state.bombs[0].cell, (1, 0));

        state.bombers[0].kit.bombs = 2;
        drop_bomb(&mut state, ME);
        assert_eq!(state.bombs.len(), 1, "one bomb in a cell");

        state.bombers[0].x = 3 * CELL;
        drop_bomb(&mut state, ME);
        assert_eq!(state.bombs.len(), 2);
    }

    #[test]
    fn owner_leaves_the_bomb_but_cannot_come_back() {
        let mut state = with_me(&OPEN, (2, 0));
        drop_bomb(&mut state, ME);

        walk(&mut state, ME, Direction::Right, 8);
        assert_eq!(me(&state).x, 3 * CELL);

        walk(&mut state, ME, Direction::Left, 8);
        assert_eq!(me(&state).x, 3 * CELL);
    }

    #[test]
    fn bomb_explodes_in_a_cross_that_walls_hold_back() {
        let mut state = with_me(&["....+", ".#.#.", "#....", ".#.#.", "....."], (2, 2));
        drop_bomb(&mut state, ME);
        state.bombers.clear();

        wait(&mut state, FUSE_TICKS - 1);
        assert!(state.blasts.is_empty());
        wait(&mut state, 1);

        assert!(state.bombs.is_empty());
        assert_eq!(state.blasts[0].arms, [2, 2, 1, 2]);
        assert!(state.blasts[0].covers((2, 0)));
        assert!(!state.blasts[0].covers((0, 2)));
        assert!(!state.blasts[0].covers((3, 3)));
        assert_eq!(state.blasts[0].cells().count(), 8);
        assert_eq!(state.map.cell(4, 0), Some(Tile::Brick));
    }

    #[test]
    fn flames_break_one_brick_in_each_direction() {
        let mut state = with_me(&["..++.", ".#.#.", ".....", ".....", "....."], (0, 0));
        state.bombers[0].kit.range = 4;
        drop_bomb(&mut state, ME);

        wait(&mut state, FUSE_TICKS);

        assert_eq!(state.map.cell(2, 0), Some(Tile::Empty));
        assert_eq!(state.map.cell(3, 0), Some(Tile::Brick));
    }

    #[test]
    fn two_bombs_at_once_do_not_shoot_through_the_same_brick() {
        let mut state = maze(&[".+...", ".....", ".....", ".....", "....."]);
        put(&mut state, ME, (0, 0));
        put(&mut state, RIVAL, (2, 0));
        let both = Inputs::from([
            (ME, inputs(ME, None, true)[&ME]),
            (RIVAL, inputs(RIVAL, None, true)[&RIVAL]),
        ]);
        step(&mut state, &both);

        wait(&mut state, FUSE_TICKS);

        assert_eq!(state.map.cell(1, 0), Some(Tile::Empty));
        assert_eq!(state.blasts[0].arms[3], 1);
        assert_eq!(state.blasts[1].arms[2], 1);
    }

    #[test]
    fn flames_set_off_other_bombs_in_the_same_tick() {
        let mut state = maze(&[".....", ".....", ".....", ".....", "....."]);
        put(&mut state, ME, (0, 0));
        put(&mut state, RIVAL, (2, 0));
        drop_bomb(&mut state, ME);
        wait(&mut state, 40);
        drop_bomb(&mut state, RIVAL);

        wait(&mut state, FUSE_TICKS - 41);

        assert!(state.bombs.is_empty());
        assert_eq!(state.blasts.len(), 2);
    }

    #[test]
    fn flames_kill_and_the_owner_scores() {
        let mut state = maze(&OPEN);
        put(&mut state, ME, (0, 0));
        put(&mut state, RIVAL, (2, 0));
        drop_bomb(&mut state, ME);
        walk(&mut state, ME, Direction::Down, 16);
        walk(&mut state, ME, Direction::Right, 8);

        wait(&mut state, FUSE_TICKS - 24);

        assert_eq!(state.scores[&ME], 1);
        assert_eq!(state.scores[&RIVAL], 0);
        assert!(state.respawns.contains_key(&RIVAL));
        assert!(!state.respawns.contains_key(&ME), "hid around the corner");
    }

    #[test]
    fn own_flames_kill_without_a_point() {
        let mut state = with_me(&OPEN, (0, 0));
        drop_bomb(&mut state, ME);

        wait(&mut state, FUSE_TICKS);

        assert!(state.bombers.is_empty());
        assert_eq!(state.scores[&ME], 0);
    }

    #[test]
    fn flames_are_deadly_while_they_last() {
        for (late, survives) in [(BLAST_TICKS - 1, false), (BLAST_TICKS, true)] {
            let mut state = with_me(&OPEN, (0, 0));
            drop_bomb(&mut state, ME);
            state.bombers.clear();
            wait(&mut state, FUSE_TICKS - 1 + late);

            put(&mut state, RIVAL, (1, 0));
            wait(&mut state, 1);

            assert_eq!(state.bombers.len() == 1, survives, "{late} ticks late");
        }
    }

    #[test]
    fn bomber_returns_with_the_first_kit() {
        let mut state = with_me(&OPEN, (0, 0));
        state.bombers[0].kit = Kit {
            bombs: 1,
            ..BEST_KIT
        };
        drop_bomb(&mut state, ME);
        wait(&mut state, FUSE_TICKS);
        assert!(state.bombers.is_empty());

        wait(&mut state, RESPAWN_TICKS - 1);
        assert!(state.bombers.is_empty());
        wait(&mut state, 1);

        assert_eq!(me(&state).kit, FIRST_KIT);
    }

    #[test]
    fn items_upgrade_the_kit_up_to_the_limit() {
        let mut state = with_me(&OPEN, (0, 0));
        for upgrade in [Upgrade::Bomb, Upgrade::Range, Upgrade::Speed] {
            for id in 0..10 {
                let cell = (0, 0);
                state.items.push(Item { id, cell, upgrade });
            }
        }
        state.items.push(Item {
            id: 99,
            cell: (4, 4),
            upgrade: Upgrade::Bomb,
        });

        wait(&mut state, 1);

        assert_eq!(me(&state).kit, BEST_KIT);
        assert_eq!(state.items.len(), 1);
    }

    #[test]
    fn bricks_hide_items_and_flames_burn_those_already_lying() {
        let mut found = 0;
        for seed in 0..60 {
            let mut state = with_me(&["..+..", ".....", ".....", ".....", "....."], (0, 0));
            state.rng = Rng::new(seed);
            state.items.push(Item {
                id: 99,
                cell: (0, 2),
                upgrade: Upgrade::Speed,
            });
            drop_bomb(&mut state, ME);
            wait(&mut state, FUSE_TICKS);

            assert!(state.items.iter().all(|item| item.cell == (2, 0)));
            found += state.items.len();
        }
        assert!((10..=30).contains(&found), "{found} of 60");
    }

    #[test]
    fn brick_grows_back_when_nobody_is_near() {
        let mut state = with_me(&["+.+..", ".....", ".....", ".....", "....."], (1, 0));
        drop_bomb(&mut state, ME);
        wait(&mut state, FUSE_TICKS);
        state.respawns.clear();
        state.items = vec![Item {
            id: 99,
            cell: (0, 0),
            upgrade: Upgrade::Bomb,
        }];
        put(&mut state, RIVAL, (3, 0));

        wait(&mut state, REGROW_TICKS);

        assert_eq!(state.map.cell(0, 0), Some(Tile::Brick));
        assert!(state.items.is_empty());
        assert_eq!(state.map.cell(2, 0), Some(Tile::Empty), "someone is near");

        state.bombers.clear();
        wait(&mut state, REGROW_PAUSE);
        assert_eq!(state.map.cell(2, 0), Some(Tile::Brick));
        assert!(state.regrowth.is_empty());
    }

    fn safe_cells(state: &State, bomb: Cell) -> usize {
        let bombs = BTreeSet::from([bomb]);
        let blast = Blast::of(
            1,
            &Bomb {
                id: 1,
                owner: ME,
                cell: bomb,
                range: FIRST_KIT.range,
                explodes_at: 0,
            },
            |cell| state.map.cell(cell.0, cell.1),
            0,
        );
        let mut seen = BTreeSet::from([bomb]);
        let mut queue = VecDeque::from([bomb]);
        while let Some(cell) = queue.pop_front() {
            for direction in Direction::ALL {
                let next = reach(cell, direction, 1);
                if is_free(&state.map, &bombs, next) && seen.insert(next) {
                    queue.push_back(next);
                }
            }
        }
        seen.into_iter().filter(|&cell| !blast.covers(cell)).count()
    }

    #[test]
    fn every_spawn_lets_you_survive_your_first_bomb() {
        for seed in 0..20 {
            let state = State::generated(seed, 160);
            for &(x, y) in &state.spawns {
                let spawn = (x / CELL, y / CELL);
                let side = Direction::ALL.into_iter().any(|direction| {
                    let cell = reach(spawn, direction, 1);
                    is_free(&state.map, &BTreeSet::new(), cell) && safe_cells(&state, cell) > 0
                });
                assert!(side, "seed {seed}, spawn {spawn:?}");
            }
        }
    }

    #[test]
    fn world_has_pillars_bricks_and_room() {
        let state = State::generated(3, 160);
        let mut count = [0; 3];
        for y in 0..80 {
            for x in 0..80 {
                count[state.map.cell(x, y).unwrap() as usize] += 1;
            }
        }
        let [empty, bricks, pillars] = count;
        assert_eq!(pillars, 39 * 39);
        assert!(
            bricks > 1500 && empty > 2000,
            "{bricks} bricks, {empty} empty"
        );
        assert_eq!(state.spawns.len(), 14 * 14);
    }

    #[test]
    fn leaving_bomber_forgets_the_score_and_its_bomb_still_explodes() {
        let mut state = with_me(&OPEN, (0, 0));
        drop_bomb(&mut state, ME);

        state.remove_bomber(ME);
        wait(&mut state, FUSE_TICKS);

        assert!(state.scores.is_empty() && state.respawns.is_empty());
        assert_eq!(state.blasts.len(), 1);
    }

    #[test]
    fn start_over_keeps_players_and_the_clock() {
        let mut state = State::generated(1, 64);
        let map = state.map.clone();
        state.add_bomber(ME);
        state.add_bomber(RIVAL);
        for _ in 0..2000 {
            step(&mut state, &inputs(ME, Some(Direction::Right), true));
        }
        assert_ne!(state.map, map);

        state.start_over(map.clone());

        assert_eq!((state.tick, state.bombers.len()), (2000, 2));
        assert_eq!(state.map, map);
        assert!(state.bombs.is_empty() && state.blasts.is_empty());
        assert!(state.regrowth.is_empty() && state.items.is_empty());
        assert!(state.scores.values().all(|&score| score == 0));
    }

    #[test]
    fn same_inputs_give_the_same_state() {
        let play = || {
            let mut state = State::generated(5, 16);
            let mut rng = Rng::new(9);
            for id in 1..=8 {
                state.add_bomber(id);
            }
            for _ in 0..3000 {
                let mut all = Inputs::new();
                for id in 1..=8 {
                    let direction = Direction::ALL.get(rng.below(5) as usize).copied();
                    all.extend(inputs(id, direction, rng.below(10) == 0));
                }
                step(&mut state, &all);
            }
            state
        };

        let (first, second) = (play(), play());

        assert_eq!(first, second);
        assert!(first.scores.values().sum::<u32>() > 0);
    }
}
