use std::collections::BTreeSet;

use crustank_bombers::{Bomber, Cell, FIRST_KIT, is_free};
use crustank_core::{Direction, Map};
use wasm_bindgen::prelude::*;

use crate::{direction_code, direction_from, tile_from};

#[wasm_bindgen]
pub struct Bombers {
    map: Map,
    bombs: BTreeSet<Cell>,
    me: Bomber,
}

#[wasm_bindgen]
impl Bombers {
    #[wasm_bindgen(constructor)]
    pub fn new(field_tiles: i32) -> Bombers {
        Bombers {
            map: Map::empty(field_tiles),
            bombs: BTreeSet::new(),
            me: Bomber {
                id: 0,
                x: 0,
                y: 0,
                direction: Direction::Down,
                kit: FIRST_KIT,
            },
        }
    }

    pub fn set_tile(&mut self, index: usize, code: u8) {
        if let Some(tile) = self.map.tiles.get_mut(index) {
            *tile = tile_from(code);
        }
    }

    pub fn clear_bombs(&mut self) {
        self.bombs.clear();
    }

    pub fn put_bomb(&mut self, cell_x: i32, cell_y: i32) {
        self.bombs.insert((cell_x, cell_y));
    }

    pub fn place(&mut self, x: i32, y: i32, direction: i32, speed: i32) {
        self.me.x = x;
        self.me.y = y;
        self.me.direction = direction_from(direction).unwrap_or(Direction::Down);
        self.me.kit.speed = speed;
    }

    pub fn step(&mut self, direction: i32) {
        if let Some(direction) = direction_from(direction) {
            let (map, bombs) = (&self.map, &self.bombs);
            self.me.walk(direction, |cell| is_free(map, bombs, cell));
        }
    }

    pub fn x(&self) -> i32 {
        self.me.x
    }

    pub fn y(&self) -> i32 {
        self.me.y
    }

    pub fn direction(&self) -> i32 {
        direction_code(self.me.direction)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crustank_bombers::{CELL, State, step};
    use crustank_core::{Input, Rng};

    use super::*;

    #[test]
    fn browser_walks_exactly_like_the_server() {
        let mut state = State::generated(4, 64);
        state.add_bomber(1);
        let mut browser = Bombers::new(64);
        let mut rng = Rng::new(11);
        let mut direction = -1;
        let mut walked = 0;

        for _ in 0..4000 {
            let Some(bomber) = state.bombers.first() else {
                step(&mut state, &BTreeMap::new());
                continue;
            };
            if rng.below(8) == 0 {
                direction = rng.below(5) - 1;
            }
            browser.clear_bombs();
            for bomb in &state.bombs {
                browser.put_bomb(bomb.cell.0, bomb.cell.1);
            }
            for (index, &tile) in state.map.tiles.iter().enumerate() {
                browser.set_tile(index, tile as u8);
            }
            let before = (bomber.x, bomber.y);
            let way = direction_code(bomber.direction);
            browser.place(bomber.x, bomber.y, way, bomber.kit.speed);
            browser.step(direction);

            let input = Input {
                direction: direction_from(direction),
                fire: rng.below(40) == 0,
                rewind: 0,
            };
            step(&mut state, &BTreeMap::from([(1, input)]));

            if let Some(bomber) = state.bombers.first() {
                assert_eq!((browser.x(), browser.y()), (bomber.x, bomber.y));
                assert_eq!(browser.direction(), direction_code(bomber.direction));
                walked += i32::from(before != (bomber.x, bomber.y));
            }
        }
        assert!(walked > 500, "{walked} steps");
    }

    #[test]
    fn bomb_closes_the_way() {
        let mut browser = Bombers::new(64);
        browser.put_bomb(2, 0);

        for _ in 0..60 {
            browser.step(3);
        }

        assert_eq!(browser.x(), CELL);
    }
}
