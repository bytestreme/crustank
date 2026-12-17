use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
};

use crustank_bombers::{Bomber, CELL, Cell, reach};
use crustank_core::{Direction, Map, Tile};

use crate::danger::{Danger, FOREVER, Window};

const FARTHEST: i32 = 9;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub direction: Direction,
    pub starts_at: u64,
}

#[derive(Debug, Clone)]
pub struct Stop {
    pub cell: Cell,
    pub arrival: u64,
    window: Window,
    first: Option<Step>,
}

pub struct Routes {
    pub stops: Vec<Stop>,
}

impl Stop {
    pub fn is_refuge(&self) -> bool {
        self.window.until == FOREVER
    }
}

impl Routes {
    pub fn explore(map: &Map, danger: &Danger, me: &Bomber, tick: u64, margin: u64) -> Self {
        Self::search(map, danger, me, tick, margin, |_| false)
    }

    pub fn can_escape(map: &Map, danger: &Danger, me: &Bomber, tick: u64, margin: u64) -> bool {
        let found = Self::search(map, danger, me, tick, margin, Stop::is_refuge);
        found.stops.last().is_some_and(Stop::is_refuge)
    }

    fn search(
        map: &Map,
        danger: &Danger,
        me: &Bomber,
        tick: u64,
        margin: u64,
        is_enough: impl Fn(&Stop) -> bool,
    ) -> Self {
        let start = Stop {
            cell: me.cell(),
            arrival: tick,
            window: danger.stay(me.cell(), tick),
            first: None,
        };
        let mut best = BTreeMap::from([((start.cell, start.window.until), tick)]);
        let mut queue = BinaryHeap::from([Reverse((tick, 0))]);
        let mut seen = vec![start.clone()];
        let mut stops = Vec::new();

        while let Some(Reverse((_, index))) = queue.pop() {
            let stop = seen[index].clone();
            if best[&(stop.cell, stop.window.until)] < stop.arrival {
                continue;
            }
            if is_enough(&stop) {
                stops.push(stop);
                break;
            }
            for direction in Direction::ALL {
                let next = reach(stop.cell, direction, 1);
                let far = (next.0 - start.cell.0)
                    .abs()
                    .max((next.1 - start.cell.1).abs());
                if map.cell(next.0, next.1) != Some(Tile::Empty) || far > FARTHEST {
                    continue;
                }
                let place = if index == 0 {
                    (me.x, me.y)
                } else {
                    (stop.cell.0 * CELL, stop.cell.1 * CELL)
                };
                let way = (next.0 * CELL - place.0).abs() + (next.1 * CELL - place.1).abs();
                let walk = ticks(way, me.kit.speed);
                let cross = ticks((way - CELL / 2).max(0), me.kit.speed);
                for window in danger.entries(next) {
                    let leaves = stop
                        .arrival
                        .max((window.from + margin).saturating_sub(cross));
                    let crosses = leaves + cross;
                    let is_late = stop.window.until != FOREVER
                        && crosses + margin > stop.window.until
                        || window.until != FOREVER && crosses + margin > window.until;
                    if is_late {
                        continue;
                    }
                    let arrival = leaves + walk;
                    let known = best.entry((next, window.until)).or_insert(FOREVER);
                    if arrival >= *known {
                        continue;
                    }
                    *known = arrival;
                    queue.push(Reverse((arrival, seen.len())));
                    seen.push(Stop {
                        cell: next,
                        arrival,
                        window,
                        first: stop.first.or(Some(Step {
                            direction,
                            starts_at: leaves,
                        })),
                    });
                }
            }
            stops.push(stop);
        }
        Self { stops }
    }

    pub fn nearest_refuge(&self) -> Option<&Stop> {
        self.stops.iter().find(|stop| stop.is_refuge())
    }
}

impl Stop {
    pub fn move_now(&self, tick: u64) -> Option<Direction> {
        self.first
            .filter(|step| step.starts_at <= tick)
            .map(|step| step.direction)
    }
}

fn ticks(distance: i32, speed: i32) -> u64 {
    (distance + speed - 1).div_euclid(speed) as u64
}

#[cfg(test)]
mod tests {
    use crustank_bombers::{BLAST_TICKS, Bomb, FIRST_KIT};

    use super::*;

    const MARGIN: u64 = 2;

    fn corridor() -> Map {
        let mut map = Map::empty(20);
        for x in 0..10 {
            for y in 1..10 {
                map.fill_cell(x, y, Tile::Concrete);
            }
        }
        map
    }

    fn bomber(x: i32) -> Bomber {
        Bomber {
            id: 1,
            x,
            y: 0,
            direction: Direction::Down,
            kit: FIRST_KIT,
        }
    }

    fn bomb(cell: Cell, range: i32, explodes_at: u64) -> Bomb {
        Bomb {
            id: 0,
            owner: 2,
            cell,
            range,
            explodes_at,
        }
    }

    fn stop(routes: &Routes, cell: Cell) -> Option<&Stop> {
        routes.stops.iter().find(|stop| stop.cell == cell)
    }

    #[test]
    fn way_takes_as_long_as_the_walk() {
        let map = corridor();
        let danger = Danger::default();

        let routes = Routes::explore(&map, &danger, &bomber(CELL / 2), 100, MARGIN);

        let ticks_per_cell = (CELL / FIRST_KIT.speed) as u64;
        assert_eq!(routes.stops[0].cell, (1, 0));
        let far = stop(&routes, (4, 0)).unwrap();
        assert_eq!(far.arrival, 100 + 3 * ticks_per_cell + ticks_per_cell / 2);
        assert_eq!(far.move_now(100), Some(Direction::Right));
    }

    #[test]
    fn flames_on_the_way_are_waited_out() {
        let map = corridor();
        let danger = Danger::of(&map, &[bomb((5, 0), 1, 20)], []);

        let routes = Routes::explore(&map, &danger, &bomber(3 * CELL), 10, MARGIN);

        let behind = stop(&routes, (7, 0)).unwrap();
        assert!(behind.is_refuge());
        assert!(behind.arrival > 20 + BLAST_TICKS);
        assert_eq!(behind.move_now(10), None);
        assert_eq!(behind.move_now(20 + BLAST_TICKS), Some(Direction::Right));
    }

    #[test]
    fn slow_bomber_has_no_way_out_of_a_long_blast() {
        let map = corridor();
        let long = |explodes_at| Danger::of(&map, &[bomb((0, 0), 5, explodes_at)], []);

        let late = Routes::explore(&map, &long(30), &bomber(CELL), 10, MARGIN);
        let early = Routes::explore(&map, &long(60), &bomber(CELL), 10, MARGIN);

        assert!(late.nearest_refuge().is_none());
        assert_eq!(early.nearest_refuge().unwrap().cell, (6, 0));
    }
}
