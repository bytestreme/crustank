use crustank_core::{Direction, Rng, Tile};
use crustank_tanks::{BULLET_SIZE, TANK_SIZE, advance};

use crate::{
    Decision,
    path::{self, Cell, DIRECTIONS},
    sight::{MUZZLE, Sight, Spot},
};

const FIRE_RANGE: i32 = 12 * TANK_SIZE;
const REPLAN_TICKS: u32 = 15;
const PATROL_TICKS: u32 = 150;
const PATROL_REACH: i32 = 16;
const STUCK_TICKS: u32 = 12;
const ESCAPE_TICKS: u32 = 10;

pub struct Hunter {
    rng: Rng,
    route: Vec<Cell>,
    planned_at: u32,
    patrol: Option<(Cell, u32)>,
    last_spot: Option<Spot>,
    still: u32,
    escape: Option<(Direction, u32)>,
}

impl Hunter {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: Rng::new(seed),
            route: Vec::new(),
            planned_at: 0,
            patrol: None,
            last_spot: None,
            still: 0,
            escape: None,
        }
    }

    pub fn decide(&mut self, sight: &Sight) -> Decision {
        let Some(me) = sight.own() else {
            self.route.clear();
            self.patrol = None;
            self.last_spot = None;
            self.escape = None;
            return Decision::default();
        };

        if let Some(direction) = shot(sight, me) {
            self.still = 0;
            self.last_spot = Some(me);
            let facing = me.direction == direction;
            return Decision {
                direction: (!facing).then_some(direction),
                fire: facing,
            };
        }
        if let Some(direction) = self.escape_route(me) {
            return Decision {
                direction: Some(direction),
                fire: true,
            };
        }
        self.drive(sight, me)
    }

    fn escape_route(&mut self, me: Spot) -> Option<Direction> {
        let moved = self
            .last_spot
            .is_none_or(|last| (last.x, last.y) != (me.x, me.y));
        self.still = if moved { 0 } else { self.still + 1 };
        self.last_spot = Some(me);

        if self.still >= STUCK_TICKS && self.escape.is_none() {
            let direction = DIRECTIONS[self.rng.below(4) as usize];
            self.escape = Some((direction, ESCAPE_TICKS));
            self.route.clear();
            self.patrol = None;
            self.still = 0;
        }
        let (direction, left) = self.escape?;
        self.escape = (left > 1).then_some((direction, left - 1));
        Some(direction)
    }

    fn drive(&mut self, sight: &Sight, me: Spot) -> Decision {
        let here = Cell::under(me);
        let goal = match sight.nearest_enemy(me) {
            Some(enemy) => {
                self.patrol = None;
                Cell::under(enemy)
            }
            None => self.patrol_goal(sight, here),
        };

        let on_route = self.route.contains(&here);
        let goal_moved = self.route.last().is_none_or(|last| last.distance(goal) > 2);
        let outdated = sight.tick.saturating_sub(self.planned_at) >= REPLAN_TICKS;
        if !on_route || goal_moved || outdated {
            self.route = path::around_tanks(sight, me, goal).unwrap_or_default();
            self.planned_at = sight.tick;
            if self.route.is_empty() {
                self.patrol = None;
            }
        }

        let next = self
            .route
            .iter()
            .position(|step| *step == here)
            .and_then(|at| self.route.get(at + 1));
        let Some(&next) = next else {
            return Decision::default();
        };
        let direction = here.direction_to(next);
        let bricks_ahead = path::obstacle(&sight.map, next) == Tile::Brick;
        Decision {
            direction,
            fire: bricks_ahead && direction == Some(me.direction),
        }
    }

    fn patrol_goal(&mut self, sight: &Sight, here: Cell) -> Cell {
        if let Some((goal, until)) = self.patrol
            && goal != here
            && sight.tick < until
        {
            return goal;
        }
        let mut offset = || self.rng.below(2 * PATROL_REACH + 1) - PATROL_REACH;
        let last = sight.map.size - 2;
        let goal = Cell {
            column: (here.column + offset()).clamp(0, last),
            row: (here.row + offset()).clamp(0, last),
        };
        self.patrol = Some((goal, sight.tick + PATROL_TICKS));
        goal
    }
}

fn shot(sight: &Sight, me: Spot) -> Option<Direction> {
    sight
        .tanks
        .iter()
        .filter(|&(&id, _)| id != sight.me)
        .filter_map(|(_, &enemy)| {
            let direction = line_of_fire(me, enemy)?;
            let facing = me.direction == direction;
            let distance = (enemy.x - me.x).abs().max((enemy.y - me.y).abs());
            let hits_from = |spot: Spot| {
                line_of_fire(spot, enemy) == Some(direction)
                    && !concrete_between(sight, spot, enemy, direction)
            };
            let hits = distance <= FIRE_RANGE
                && hits_from(me)
                && (facing || hits_from(turned(me, direction)));
            hits.then_some((!facing, distance, direction))
        })
        .min_by_key(|&(turn, distance, _)| (turn, distance))
        .map(|(_, _, direction)| direction)
}

fn turned(me: Spot, direction: Direction) -> Spot {
    let (x, y) = advance(me.x, me.y, direction);
    Spot { x, y, direction }
}

fn line_of_fire(me: Spot, enemy: Spot) -> Option<Direction> {
    let crosses =
        |muzzle: i32, target: i32| muzzle < target + TANK_SIZE && target < muzzle + BULLET_SIZE;
    if crosses(me.y + MUZZLE, enemy.y) && enemy.x != me.x {
        return Some(if enemy.x > me.x {
            Direction::Right
        } else {
            Direction::Left
        });
    }
    if crosses(me.x + MUZZLE, enemy.x) && enemy.y != me.y {
        return Some(if enemy.y > me.y {
            Direction::Down
        } else {
            Direction::Up
        });
    }
    None
}

fn concrete_between(sight: &Sight, me: Spot, enemy: Spot, direction: Direction) -> bool {
    let distance = (enemy.x - me.x).abs().max((enemy.y - me.y).abs());
    (0..distance)
        .step_by(BULLET_SIZE as usize)
        .any(|passed| sight.on_shot_line(me, direction, passed) == Tile::Concrete)
}

#[cfg(test)]
mod tests {
    use crustank_core::{Input, Inputs, Map, TILE};
    use crustank_tanks::{State, step};

    use super::*;

    const SIZE: i32 = 40;

    fn spot(x: i32, y: i32, direction: Direction) -> Spot {
        Spot { x, y, direction }
    }

    fn sight(map: Map, me: Spot, enemy: Spot) -> Sight {
        let mut sight = Sight::new(1, map);
        sight.tanks.insert(1, me);
        sight.tanks.insert(2, enemy);
        sight
    }

    fn fill(map: &mut Map, columns: std::ops::Range<i32>, rows: std::ops::Range<i32>, tile: Tile) {
        for row in rows {
            for column in columns.clone() {
                map.tiles[(row * map.size + column) as usize] = tile;
            }
        }
    }

    #[test]
    fn turns_to_the_enemy_and_then_fires() {
        let enemy = spot(120, 40, Direction::Up);
        let turned_away = sight(Map::empty(SIZE), spot(40, 40, Direction::Up), enemy);
        let facing = sight(Map::empty(SIZE), spot(40, 40, Direction::Right), enemy);

        let turn = Hunter::new(1).decide(&turned_away);
        let fire = Hunter::new(1).decide(&facing);

        assert_eq!(turn.direction, Some(Direction::Right));
        assert!(!turn.fire);
        assert_eq!(fire.direction, None);
        assert!(fire.fire);
    }

    #[test]
    fn does_not_waste_shots_on_concrete() {
        let mut map = Map::empty(SIZE);
        fill(&mut map, 9..10, 3..9, Tile::Concrete);
        let sight = sight(
            map,
            spot(40, 40, Direction::Right),
            spot(120, 40, Direction::Up),
        );

        let decision = Hunter::new(1).decide(&sight);

        assert!(!decision.fire);
        assert!(decision.direction.is_some());
    }

    #[test]
    fn shoots_bricks_that_stand_on_the_route() {
        let mut map = Map::empty(SIZE);
        fill(&mut map, 7..9, 0..SIZE, Tile::Brick);
        let sight = sight(
            map,
            spot(40, 40, Direction::Right),
            spot(160, 120, Direction::Up),
        );
        let mut hunter = Hunter::new(1);
        hunter.route = (5..=20).map(|column| Cell { column, row: 5 }).collect();
        hunter.route.push(Cell {
            column: 20,
            row: 15,
        });

        let decision = hunter.decide(&sight);

        assert_eq!(decision.direction, Some(Direction::Right));
        assert!(decision.fire);
    }

    #[test]
    fn dead_hunter_does_nothing() {
        let mut sight = Sight::new(1, Map::empty(SIZE));
        sight.tanks.insert(2, spot(40, 40, Direction::Up));

        assert_eq!(Hunter::new(1).decide(&sight), Decision::default());
    }

    fn hunt(map: Map, target: (i32, i32), limit: u32) -> Option<u32> {
        let mut state = State::with_map(map, vec![(0, 0), target]);
        state.add_tank(2);
        state.add_tank(1);
        for tank in &mut state.tanks {
            (tank.x, tank.y) = if tank.id == 1 { (16, 16) } else { target };
        }
        let mut hunter = Hunter::new(3);
        let mut sight = Sight::new(1, state.map.clone());

        for tick in 0..limit {
            sight.tick = tick;
            sight.map = state.map.clone();
            sight.tanks = state
                .tanks
                .iter()
                .map(|tank| (tank.id, spot(tank.x, tank.y, tank.direction)))
                .collect();
            let decision = hunter.decide(&sight);
            let input = Input {
                direction: decision.direction,
                fire: decision.fire,
                rewind: 0,
            };
            step(&mut state, &Inputs::from([(1, input)]));
            if state.scores[&1] > 0 {
                return Some(tick);
            }
        }
        None
    }

    #[test]
    fn hunter_reaches_a_target_behind_concrete() {
        let mut map = Map::empty(SIZE);
        fill(&mut map, 10..12, 0..30, Tile::Concrete);
        fill(&mut map, 20..22, 10..SIZE, Tile::Concrete);

        assert!(hunt(map, (30 * TILE, 30 * TILE), 1500).is_some());
    }

    #[test]
    fn hunter_digs_into_a_brick_fortress() {
        let mut map = Map::empty(SIZE);
        fill(&mut map, 24..32, 24..32, Tile::Brick);
        fill(&mut map, 27..29, 27..29, Tile::Empty);

        assert!(hunt(map, (27 * TILE, 27 * TILE), 1500).is_some());
    }

    #[test]
    fn does_not_turn_when_the_turn_itself_loses_the_target() {
        let me = spot(200, 150, Direction::Up);
        let sight = sight(Map::empty(SIZE), me, spot(40, 142, Direction::Up));

        assert_eq!(line_of_fire(me, sight.tanks[&2]), Some(Direction::Left));
        assert_eq!(shot(&sight, me), None);
    }

    #[test]
    fn does_not_turn_when_concrete_covers_the_target_after_the_turn() {
        let mut map = Map::empty(SIZE);
        fill(&mut map, 26..27, 8..9, Tile::Concrete);
        let me = spot(198, 16, Direction::Left);
        let sight = sight(map, me, spot(200, 120, Direction::Up));

        assert_eq!(line_of_fire(me, sight.tanks[&2]), Some(Direction::Down));
        assert_eq!(shot(&sight, me), None);
    }
}
