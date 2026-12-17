use std::collections::BTreeMap;

use crustank_bombers::{BEST_KIT, Blast, Bomb, Bomber, CELL, Cell, Kit, Upgrade, reach};
use crustank_core::{Direction, Map, Rng, Tile};

use crate::{
    Decision,
    danger::Danger,
    routes::{Routes, Stop},
    yard::{Foresight, Yard, bomb_of, can_place},
};

const MARGIN: u64 = 2;
const ITEM: i32 = 30;
const BRICK: i32 = 12;
const ENEMY: i32 = 20;
const ENEMY_PER_UPGRADE: i32 = 6;
const PATIENCE_TICKS: i32 = 30;
const SHUN_TICKS: u64 = 60;
const WANDER_TICKS: u64 = 120;
const WANDER_CELLS: i32 = 4;
const TRAP_REACH: i32 = 3;
const REST_TICKS: u64 = 4;

pub struct Sapper {
    rng: Rng,
    goal: Option<(Cell, u64)>,
    shunned: BTreeMap<Cell, u64>,
    held: Option<Held>,
    rests: bool,
}

struct Held {
    decision: Decision,
    until: Until,
    bombs: Vec<(Cell, u64)>,
}

enum Until {
    Tick(u64),
    Center(i32, i32),
}

impl Held {
    fn suits(&self, foresight: &Foresight) -> bool {
        let Foresight {
            tick, me, bombs, ..
        } = foresight;
        let goes_on = match (&self.until, self.decision.direction) {
            (Until::Tick(until), _) => tick < until,
            (Until::Center(x, y), Some(direction)) => ahead(me, direction, (*x, *y)) > 0,
            (Until::Center(..), None) => false,
        };
        goes_on && self.bombs == timetable(bombs)
    }
}

struct Scene<'a> {
    yard: &'a Yard,
    foresight: Foresight,
    danger: Danger,
}

impl Sapper {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: Rng::new(seed),
            goal: None,
            shunned: BTreeMap::new(),
            held: None,
            rests: false,
        }
    }

    pub fn decide(&mut self, yard: &Yard, sent: impl IntoIterator<Item = Decision>) -> Decision {
        let Some(foresight) = yard.foresee(sent) else {
            self.goal = None;
            self.held = None;
            self.shunned.clear();
            return Decision::default();
        };
        if let Some(held) = &self.held
            && held.suits(&foresight)
        {
            return held.decision;
        }
        let Foresight {
            tick, me, bombs, ..
        } = &foresight;
        let (tick, me, bombs) = (*tick, me.clone(), timetable(bombs));
        let decision = self.plan(yard, foresight);
        let until = match decision.direction {
            Some(direction) => next_center(&me, direction),
            None if decision.fire => Until::Tick(tick),
            None if self.rests => Until::Tick(tick + REST_TICKS),
            None => Until::Tick(tick),
        };
        self.held = Some(Held {
            decision,
            until,
            bombs,
        });
        decision
    }

    fn plan(&mut self, yard: &Yard, foresight: Foresight) -> Decision {
        let tick = foresight.tick;
        let scene = Scene::new(yard, foresight);
        self.shunned.retain(|_, until| *until > tick);

        let routes = scene.routes(MARGIN);
        self.rests = routes.stops[0].is_refuge();
        if !self.rests {
            return flee(&scene, &routes);
        }
        let may_place = can_place(&scene.foresight.me, &scene.foresight.bombs);
        if may_place && scene.traps_someone() {
            return bomb();
        }
        let Some(stop) = self.choose(&scene, &routes) else {
            return Decision::default();
        };
        if stop.cell == scene.foresight.me.cell() && may_place && scene.worth_bombing(stop.cell) > 0
        {
            if scene
                .with_my_bomb()
                .routes(MARGIN)
                .nearest_refuge()
                .is_some()
            {
                self.goal = None;
                return bomb();
            }
            self.shunned.insert(stop.cell, tick + SHUN_TICKS);
        }
        Decision {
            direction: stop.move_now(tick),
            fire: false,
        }
    }

    fn choose<'a>(&mut self, scene: &Scene, routes: &'a Routes) -> Option<&'a Stop> {
        let refuges = || routes.stops.iter().filter(|stop| stop.is_refuge());
        let held = self.goal.map(|(cell, _)| cell);
        let score = |stop: &&Stop| {
            let bombing = if self.shunned.contains_key(&stop.cell) {
                0
            } else {
                scene.worth_bombing(stop.cell)
            };
            let worth = bombing + scene.worth_taking(stop.cell);
            let travel = (stop.arrival - scene.foresight.tick) as i32;
            let loyal = if held == Some(stop.cell) { 16 } else { 10 };
            worth * loyal * 100 / (travel + PATIENCE_TICKS)
        };
        if let Some((value, best)) = refuges()
            .map(|stop| (score(&stop), stop))
            .max_by_key(|&(value, stop)| (value, std::cmp::Reverse(stop.arrival)))
            && value > 0
        {
            self.goal = Some((best.cell, scene.foresight.tick + WANDER_TICKS));
            return Some(best);
        }

        if let Some((cell, until)) = self.goal
            && until > scene.foresight.tick
            && cell != scene.foresight.me.cell()
            && let Some(stop) = refuges().find(|stop| stop.cell == cell)
        {
            return Some(stop);
        }
        let here = scene.foresight.me.cell();
        let far: Vec<&Stop> = refuges()
            .filter(|stop| distance(stop.cell, here) >= WANDER_CELLS)
            .collect();
        if far.is_empty() {
            return None;
        }
        let stop = far[self.rng.below(far.len() as i32) as usize];
        self.goal = Some((stop.cell, scene.foresight.tick + WANDER_TICKS));
        Some(stop)
    }
}

impl<'a> Scene<'a> {
    fn new(yard: &'a Yard, foresight: Foresight) -> Self {
        Self {
            danger: Danger::of(&yard.map, &foresight.all_bombs(), yard.blasts.values()),
            yard,
            foresight,
        }
    }

    fn routes(&self, margin: u64) -> Routes {
        let Foresight { tick, me, .. } = &self.foresight;
        Routes::explore(&self.yard.map, &self.danger, me, *tick, margin)
    }

    fn with_my_bomb(&self) -> Self {
        let mut next = self.foresight.clone();
        next.bombs.push(bomb_of(&next.me, next.tick));
        next.tick += 1;
        Self::new(self.yard, next)
    }

    fn enemies(&self) -> impl Iterator<Item = &Bomber> {
        let me = self.yard.me;
        self.yard.bombers.values().filter(move |one| one.id != me)
    }

    fn traps_someone(&self) -> bool {
        let here = self.foresight.me.cell();
        let reach = self.foresight.me.kit.range + TRAP_REACH;
        let mut near = self
            .enemies()
            .filter(|enemy| distance(enemy.cell(), here) <= reach)
            .peekable();
        if near.peek().is_none() {
            return false;
        }
        let after = self.with_my_bomb();
        let is_lost = |enemy: &Bomber, scene: &Self| {
            let map = &scene.yard.map;
            let routes = Routes::explore(map, &scene.danger, enemy, scene.foresight.tick, 0);
            routes.nearest_refuge().is_none()
        };
        near.any(|enemy| is_lost(enemy, &after) && !is_lost(enemy, self))
            && after.routes(MARGIN).nearest_refuge().is_some()
    }

    fn worth_bombing(&self, cell: Cell) -> i32 {
        let bomb = Bomb {
            cell,
            ..bomb_of(&self.foresight.me, self.foresight.tick)
        };
        let blast = Blast::of(0, &bomb, |cell| tile(&self.yard.map, cell), 0);
        let bricks = blast
            .cells()
            .filter(|&cell| tile(&self.yard.map, cell) == Some(Tile::Brick))
            .filter(|&cell| self.danger.is_safe_from(cell, self.foresight.tick))
            .count() as i32;
        let enemies = self
            .enemies()
            .filter(|enemy| blast.covers(enemy.cell()))
            .count() as i32;
        bricks * BRICK + enemies * (ENEMY + ENEMY_PER_UPGRADE * upgrades(self.foresight.me.kit))
    }

    fn worth_taking(&self, cell: Cell) -> i32 {
        let kit = self.foresight.me.kit;
        let items = self.yard.items.values().filter(|item| item.cell == cell);
        let useful = items.filter(|item| match item.upgrade {
            Upgrade::Bomb => kit.bombs < BEST_KIT.bombs,
            Upgrade::Range => kit.range < BEST_KIT.range,
            Upgrade::Speed => kit.speed < BEST_KIT.speed,
        });
        useful.count() as i32 * ITEM
    }
}

fn flee(scene: &Scene, routes: &Routes) -> Decision {
    let hasty;
    let refuge = match routes.nearest_refuge() {
        Some(refuge) => Some(refuge),
        None => {
            hasty = scene.routes(0);
            hasty.nearest_refuge()
        }
    };
    Decision {
        direction: refuge.and_then(|stop| stop.move_now(scene.foresight.tick)),
        fire: false,
    }
}

fn next_center(me: &Bomber, direction: Direction) -> Until {
    let center = |cell: Cell| (cell.0 * CELL, cell.1 * CELL);
    let here = center(me.cell());
    let (x, y) = if ahead(me, direction, here) > 0 {
        here
    } else {
        center(reach(me.cell(), direction, 1))
    };
    Until::Center(x, y)
}

fn ahead(me: &Bomber, direction: Direction, (x, y): (i32, i32)) -> i32 {
    let (shift_x, shift_y) = direction.shift();
    (x - me.x) * shift_x + (y - me.y) * shift_y
}

fn timetable(bombs: &[Bomb]) -> Vec<(Cell, u64)> {
    let times = bombs.iter().map(|bomb| (bomb.cell, bomb.explodes_at));
    times.collect()
}

fn bomb() -> Decision {
    Decision {
        direction: None,
        fire: true,
    }
}

fn upgrades(kit: Kit) -> i32 {
    kit.bombs as i32 + kit.range + kit.speed - 5
}

fn tile(map: &Map, cell: Cell) -> Option<Tile> {
    map.cell(cell.0, cell.1)
}

fn distance(a: Cell, b: Cell) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use crustank_bombers::{Item, State, step};
    use crustank_core::{Input, Inputs, TICK_RATE};

    use super::*;

    const ME: u32 = 1;
    const RIVAL: u32 = 2;

    fn maze(rows: &[&str], mine: Cell) -> State {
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
        let mut state = State::with_map(map, vec![(mine.0 * CELL, mine.1 * CELL)], 1);
        state.add_bomber(ME);
        state
    }

    fn play(state: &mut State, pilot: &mut Sapper, seconds: u64) -> bool {
        for _ in 0..seconds * TICK_RATE {
            let Decision { direction, fire } = pilot.decide(&Yard::of(state, ME), []);
            let rewind = 0;
            let input = Input {
                direction,
                fire,
                rewind,
            };
            step(state, &Inputs::from([(ME, input)]));
            if state.respawns.contains_key(&ME) {
                return false;
            }
        }
        true
    }

    #[test]
    fn lone_bot_breaks_bricks_and_never_dies_at_any_delay() {
        for (seed, round_trip) in [(1, 0), (2, 0), (3, 5), (4, 12)] {
            let mut state = State::generated(seed, 64);
            state.add_bomber(ME);
            let mut pilot = Sapper::new(seed);
            let mut seen = VecDeque::new();
            let mut unconfirmed = VecDeque::from(vec![Decision::default(); round_trip]);
            let late = round_trip / 2;

            for _ in 0..120 * TICK_RATE {
                seen.push_back(Yard::of(&state, ME));
                let mut inputs = Inputs::new();
                if seen.len() > late {
                    let yard = seen.pop_front().unwrap();
                    let decision = pilot.decide(&yard, unconfirmed.iter().copied());
                    unconfirmed.push_back(decision);
                    let Decision { direction, fire } = unconfirmed[late];
                    unconfirmed.pop_front();
                    let rewind = 0;
                    inputs.insert(
                        ME,
                        Input {
                            direction,
                            fire,
                            rewind,
                        },
                    );
                }
                step(&mut state, &inputs);
                assert!(state.respawns.is_empty(), "seed {seed}, {round_trip} ticks");
            }

            let broken = state.regrowth.len();
            assert!(broken > 20, "seed {seed}: {broken} bricks");
        }
    }

    #[test]
    fn upgrade_is_picked_up() {
        let mut state = maze(&[".....", ".....", ".....", ".....", "....."], (0, 0));
        state.items.push(Item {
            id: 9,
            cell: (3, 4),
            upgrade: Upgrade::Range,
        });

        assert!(play(&mut state, &mut Sapper::new(1), 4));

        assert!(state.items.is_empty());
        assert_eq!(state.bombers[0].kit.range, 3);
    }

    #[test]
    fn opponent_in_a_dead_end_is_locked_in() {
        let rows = ["....#", ".####", ".....", ".....", "....."];
        let mut state = maze(&rows, (1, 0));
        state.bombers.push(Bomber {
            id: RIVAL,
            x: 3 * CELL,
            y: 0,
            ..state.bombers[0].clone()
        });

        let decision = Sapper::new(1).decide(&Yard::of(&state, ME), []);

        assert!(decision.fire);
        assert!(play(&mut state, &mut Sapper::new(1), 5));
        assert_eq!(state.scores[&ME], 1);
    }

    #[test]
    fn bomb_without_a_way_out_is_not_placed() {
        let mut state = maze(&["..+##", "#####", "#####", "#####", "#####"], (0, 0));
        assert!(play(&mut state, &mut Sapper::new(1), 10));
        assert!(state.bombs.is_empty());
        assert_eq!(state.map.cell(2, 0), Some(Tile::Brick));
    }
}
