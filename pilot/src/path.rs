use std::{
    cmp::{Ordering, Reverse},
    collections::BinaryHeap,
};

use crustank_core::{Direction, Map, TILE, Tile};

use crate::sight::{Sight, Spot};

const WINDOW: i32 = 24;
const STEP_COST: u32 = 4;
const TURN_COST: u32 = 6;
const BRICK_COST: u32 = 32;
const CROWD_COST: u32 = 48;
const START: u8 = u8::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub column: i32,
    pub row: i32,
}

impl Cell {
    pub fn under(spot: Spot) -> Self {
        Self {
            column: (spot.x + TILE / 2) / TILE,
            row: (spot.y + TILE / 2) / TILE,
        }
    }

    pub fn direction_to(self, next: Self) -> Option<Direction> {
        DIRECTIONS
            .into_iter()
            .find(|&direction| self.neighbour(direction) == next)
    }

    pub fn neighbour(self, direction: Direction) -> Self {
        let (column, row) = match direction {
            Direction::Up => (self.column, self.row - 1),
            Direction::Down => (self.column, self.row + 1),
            Direction::Left => (self.column - 1, self.row),
            Direction::Right => (self.column + 1, self.row),
        };
        Self { column, row }
    }

    fn behind(self, direction: Direction) -> Self {
        let ahead = self.neighbour(direction);
        Self {
            column: 2 * self.column - ahead.column,
            row: 2 * self.row - ahead.row,
        }
    }

    pub fn distance(self, other: Self) -> u32 {
        self.column.abs_diff(other.column) + self.row.abs_diff(other.row)
    }
}

pub const DIRECTIONS: [Direction; 4] = [
    Direction::Up,
    Direction::Down,
    Direction::Left,
    Direction::Right,
];

pub fn obstacle(map: &Map, cell: Cell) -> Tile {
    let mut worst = Tile::Empty;
    for row in cell.row..cell.row + 2 {
        for column in cell.column..cell.column + 2 {
            if !(0..map.size).contains(&row) || !(0..map.size).contains(&column) {
                return Tile::Concrete;
            }
            match map.tiles[(row * map.size + column) as usize] {
                Tile::Concrete => return Tile::Concrete,
                Tile::Brick => worst = Tile::Brick,
                Tile::Empty => {}
            }
        }
    }
    worst
}

pub fn around_tanks(sight: &Sight, me: Spot, goal: Cell) -> Option<Vec<Cell>> {
    let crowd: Vec<Cell> = sight
        .tanks
        .iter()
        .filter(|&(&id, _)| id != sight.me)
        .map(|(_, &spot)| Cell::under(spot))
        .collect();
    find(&sight.map, Cell::under(me), me.direction, goal, &crowd)
}

fn find(
    map: &Map,
    start: Cell,
    facing: Direction,
    goal: Cell,
    crowd: &[Cell],
) -> Option<Vec<Cell>> {
    let side = 2 * WINDOW + 1;
    let index = |cell: Cell, facing: Direction| {
        let column = cell.column - start.column + WINDOW;
        let row = cell.row - start.row + WINDOW;
        let inside = (0..side).contains(&column) && (0..side).contains(&row);
        inside.then(|| (row * side + column) as usize * DIRECTIONS.len() + facing as usize)
    };
    let cell_of = |node: usize| {
        let place = (node / DIRECTIONS.len()) as i32;
        Cell {
            column: start.column - WINDOW + place % side,
            row: start.row - WINDOW + place / side,
        }
    };
    index(goal, facing)?;

    let nodes = (side * side) as usize * DIRECTIONS.len();
    let mut costs = vec![u32::MAX; nodes];
    let mut came_facing = vec![START; nodes];
    let mut open = BinaryHeap::new();
    let first = index(start, facing)?;
    costs[first] = 0;
    let left = at_least(start, facing, goal);
    open.push(Reverse((left, left, first)));

    while let Some(Reverse((total, left, node))) = open.pop() {
        let cost = total - left;
        let cell = cell_of(node);
        if cell == goal {
            let mut route = vec![cell];
            let mut last = node;
            while came_facing[last] != START {
                let previous = cell_of(last).behind(DIRECTIONS[last % DIRECTIONS.len()]);
                let facing = DIRECTIONS[came_facing[last] as usize];
                route.push(previous);
                last = index(previous, facing)?;
            }
            route.reverse();
            return Some(route);
        }
        if cost > costs[node] {
            continue;
        }
        for (heading, direction) in DIRECTIONS.into_iter().enumerate() {
            let next = cell.neighbour(direction);
            let Some(at) = index(next, direction) else {
                continue;
            };
            let Some(price) = price(map, next, goal, crowd) else {
                continue;
            };
            let turn = if heading == node % DIRECTIONS.len() {
                0
            } else {
                TURN_COST
            };
            let total = cost + price + turn;
            if total < costs[at] {
                costs[at] = total;
                came_facing[at] = (node % DIRECTIONS.len()) as u8;
                let left = at_least(next, direction, goal);
                open.push(Reverse((total + left, left, at)));
            }
        }
    }
    None
}

fn at_least(from: Cell, facing: Direction, goal: Cell) -> u32 {
    let across = match goal.column.cmp(&from.column) {
        Ordering::Less => Some(Direction::Left),
        Ordering::Equal => None,
        Ordering::Greater => Some(Direction::Right),
    };
    let along = match goal.row.cmp(&from.row) {
        Ordering::Less => Some(Direction::Up),
        Ordering::Equal => None,
        Ordering::Greater => Some(Direction::Down),
    };
    let headings = u32::from(across.is_some()) + u32::from(along.is_some());
    let ready = [across, along].contains(&Some(facing));
    from.distance(goal) * STEP_COST + (headings - u32::from(ready)) * TURN_COST
}

fn price(map: &Map, cell: Cell, goal: Cell, crowd: &[Cell]) -> Option<u32> {
    let wall = match obstacle(map, cell) {
        Tile::Empty => 0,
        Tile::Brick => BRICK_COST,
        Tile::Concrete => return None,
    };
    let crowded = cell != goal
        && crowd.iter().any(|other| {
            cell.column.abs_diff(other.column) < 2 && cell.row.abs_diff(other.row) < 2
        });
    Some(STEP_COST + wall + if crowded { CROWD_COST } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: i32 = 30;

    fn cell(column: i32, row: i32) -> Cell {
        Cell { column, row }
    }

    fn wall(map: &mut Map, column: i32, rows: std::ops::Range<i32>, tile: Tile) {
        for row in rows {
            map.tiles[(row * map.size + column) as usize] = tile;
        }
    }

    fn is_connected(route: &[Cell]) -> bool {
        route.windows(2).all(|pair| pair[0].distance(pair[1]) == 1)
    }

    #[test]
    fn open_field_gives_the_shortest_route() {
        let map = Map::empty(SIZE);

        let route = find(&map, cell(2, 2), Direction::Right, cell(8, 5), &[]).unwrap();

        assert_eq!(route.len(), 6 + 3 + 1);
        assert_eq!((route[0], route[9]), (cell(2, 2), cell(8, 5)));
        assert!(is_connected(&route));
    }

    #[test]
    fn route_goes_around_concrete() {
        let mut map = Map::empty(SIZE);
        wall(&mut map, 6, 0..20, Tile::Concrete);

        let route = find(&map, cell(2, 2), Direction::Right, cell(10, 2), &[]).unwrap();

        assert!(route.iter().any(|cell| cell.row >= 20));
        assert!(
            route
                .iter()
                .all(|cell| obstacle(&map, *cell) == Tile::Empty)
        );
        assert!(is_connected(&route));
    }

    #[test]
    fn route_breaks_bricks_when_the_detour_is_long() {
        let mut map = Map::empty(SIZE);
        wall(&mut map, 6, 0..SIZE, Tile::Brick);

        let route = find(&map, cell(2, 2), Direction::Right, cell(10, 2), &[]).unwrap();

        assert!(
            route
                .iter()
                .any(|cell| obstacle(&map, *cell) == Tile::Brick)
        );
        assert_eq!(route.len(), 9);
    }

    #[test]
    fn route_turns_as_rarely_as_possible() {
        let map = Map::empty(SIZE);

        let route = find(&map, cell(2, 2), Direction::Down, cell(12, 12), &[]).unwrap();

        assert_eq!(route.len(), 21);
        assert_eq!(route[10], cell(2, 12));
    }

    #[test]
    fn sealed_goal_has_no_route() {
        let mut map = Map::empty(SIZE);
        wall(&mut map, 6, 0..SIZE, Tile::Concrete);

        assert!(find(&map, cell(2, 2), Direction::Right, cell(10, 2), &[]).is_none());
    }

    #[test]
    fn route_avoids_other_tanks() {
        let map = Map::empty(SIZE);

        let route = find(
            &map,
            cell(2, 5),
            Direction::Right,
            cell(12, 5),
            &[cell(7, 5)],
        )
        .unwrap();

        assert!(
            route
                .iter()
                .all(|step| { step.column.abs_diff(7) >= 2 || step.row.abs_diff(5) >= 2 })
        );
    }

    #[test]
    fn far_goal_is_out_of_reach() {
        let map = Map::empty(200);

        assert!(find(&map, cell(100, 100), Direction::Right, cell(150, 100), &[]).is_none());
    }
}
