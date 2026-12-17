use std::collections::BTreeMap;

use crustank_core::{Direction, Map, TILE, Tile};
use crustank_tanks::{BULLET_SIZE, TANK_SIZE};

pub const MUZZLE: i32 = (TANK_SIZE - BULLET_SIZE) / 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub x: i32,
    pub y: i32,
    pub direction: Direction,
}

impl Spot {
    pub fn distance(self, other: Self) -> i32 {
        (self.x - other.x).abs() + (self.y - other.y).abs()
    }

    pub fn ahead(self, distance: i32) -> Self {
        let (x, y) = match self.direction {
            Direction::Up => (self.x, self.y - distance),
            Direction::Down => (self.x, self.y + distance),
            Direction::Left => (self.x - distance, self.y),
            Direction::Right => (self.x + distance, self.y),
        };
        Self { x, y, ..self }
    }
}

pub struct Sight {
    pub me: u32,
    pub tick: u32,
    pub reload: u32,
    pub map: Map,
    pub tanks: BTreeMap<u32, Spot>,
    moved_at: BTreeMap<u32, u32>,
    pub bullets: Vec<Spot>,
}

impl Sight {
    pub fn new(me: u32, map: Map) -> Self {
        Self {
            me,
            tick: 0,
            reload: 0,
            map,
            tanks: BTreeMap::new(),
            moved_at: BTreeMap::new(),
            bullets: Vec::new(),
        }
    }

    pub fn place(&mut self, id: u32, spot: Spot) {
        if self.tanks.insert(id, spot) != Some(spot) {
            self.moved_at.insert(id, self.tick);
        }
    }

    pub fn forget(&mut self, id: u32) {
        self.tanks.remove(&id);
        self.moved_at.remove(&id);
    }

    pub fn clear(&mut self) {
        self.tanks.clear();
        self.moved_at.clear();
    }

    pub fn idle(&self, id: u32) -> u32 {
        self.moved_at
            .get(&id)
            .map_or(0, |&moved_at| self.tick.saturating_sub(moved_at))
    }

    pub fn own(&self) -> Option<Spot> {
        self.tanks.get(&self.me).copied()
    }

    pub fn nearest_enemy(&self, me: Spot) -> Option<Spot> {
        self.enemies()
            .map(|(_, spot)| spot)
            .min_by_key(|&spot| me.distance(spot))
    }

    pub fn enemies(&self) -> impl Iterator<Item = (u32, Spot)> {
        self.tanks
            .iter()
            .filter(|&(&id, _)| id != self.me)
            .map(|(&id, &spot)| (id, spot))
    }

    pub fn tile_at(&self, x: i32, y: i32) -> Tile {
        self.tile(x.div_euclid(TILE), y.div_euclid(TILE))
    }

    pub fn tile(&self, column: i32, row: i32) -> Tile {
        let size = self.map.size;
        if (0..size).contains(&column) && (0..size).contains(&row) {
            self.map.tiles[(row * size + column) as usize]
        } else {
            Tile::Concrete
        }
    }

    pub fn on_shot_line(&self, me: Spot, direction: Direction, passed: i32) -> Tile {
        let muzzle = Spot {
            x: me.x + MUZZLE,
            y: me.y + MUZZLE,
            direction,
        };
        let Spot { x, y, .. } = muzzle.ahead(passed);
        let last = BULLET_SIZE - 1;
        match (self.tile_at(x, y), self.tile_at(x + last, y + last)) {
            (Tile::Concrete, _) | (_, Tile::Concrete) => Tile::Concrete,
            (Tile::Brick, _) | (_, Tile::Brick) => Tile::Brick,
            _ => Tile::Empty,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tank_is_idle_until_it_moves_or_leaves() {
        let mut sight = Sight::new(1, Map::empty(32));
        let spot = |x| Spot {
            x,
            y: 8,
            direction: Direction::Right,
        };
        let mut at = |tick, x| {
            sight.tick = tick;
            match x {
                Some(x) => sight.place(2, spot(x)),
                None => sight.forget(2),
            }
            sight.idle(2)
        };

        let idle = [
            at(10, Some(8)),
            at(15, Some(8)),
            at(16, Some(10)),
            at(20, Some(10)),
            at(21, None),
            at(22, Some(10)),
        ];

        assert_eq!(idle, [0, 5, 0, 4, 0, 0]);
    }
}
