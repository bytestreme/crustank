use crustank_core::{Direction, Input, Inputs, Map, Tile};
use crustank_tanks::{State, Tank};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn tick_rate() -> u32 {
    crustank_core::TICK_RATE as u32
}

#[wasm_bindgen]
pub fn tile() -> i32 {
    crustank_core::TILE
}

#[wasm_bindgen]
pub fn tank_size() -> i32 {
    crustank_tanks::TANK_SIZE
}

#[wasm_bindgen]
pub fn bullet_size() -> i32 {
    crustank_tanks::BULLET_SIZE
}

#[wasm_bindgen]
pub fn bullet_speed() -> i32 {
    crustank_tanks::BULLET_SPEED
}

#[wasm_bindgen]
pub struct Game {
    state: State,
}

#[wasm_bindgen]
impl Game {
    #[wasm_bindgen(constructor)]
    pub fn new(field_tiles: i32) -> Game {
        Game {
            state: State::with_map(Map::empty(field_tiles), Vec::new()),
        }
    }

    pub fn set_tiles(&mut self, codes: &[u8]) {
        self.state.map.tiles = codes.iter().map(|&code| tile_from(code)).collect();
    }

    pub fn set_tile(&mut self, index: usize, code: u8) {
        if let Some(tile) = self.state.map.tiles.get_mut(index) {
            *tile = tile_from(code);
        }
    }

    pub fn clear_tanks(&mut self) {
        self.state.tanks.clear();
    }

    pub fn put_tank(&mut self, id: u32, x: i32, y: i32, direction: i32) {
        self.state.tanks.push(Tank {
            id,
            x,
            y,
            direction: direction_from(direction).unwrap_or(Direction::Up),
            ready_at: 0,
        });
    }

    pub fn step(&mut self, id: u32, direction: i32) {
        let mut inputs = Inputs::new();
        inputs.insert(
            id,
            Input {
                direction: direction_from(direction),
                fire: false,
                rewind: 0,
            },
        );
        crustank_tanks::step(&mut self.state, &inputs);
    }

    pub fn tank_x(&self, id: u32) -> i32 {
        self.tank(id).map_or(-1, |tank| tank.x)
    }

    pub fn tank_y(&self, id: u32) -> i32 {
        self.tank(id).map_or(-1, |tank| tank.y)
    }

    pub fn tank_direction(&self, id: u32) -> i32 {
        self.tank(id)
            .map_or(-1, |tank| direction_code(tank.direction))
    }
}

impl Game {
    fn tank(&self, id: u32) -> Option<&Tank> {
        self.state.tanks.iter().find(|tank| tank.id == id)
    }
}

fn tile_from(code: u8) -> Tile {
    match code {
        1 => Tile::Brick,
        2 => Tile::Concrete,
        _ => Tile::Empty,
    }
}

fn direction_from(code: i32) -> Option<Direction> {
    match code {
        0 => Some(Direction::Up),
        1 => Some(Direction::Down),
        2 => Some(Direction::Left),
        3 => Some(Direction::Right),
        _ => None,
    }
}

fn direction_code(direction: Direction) -> i32 {
    match direction {
        Direction::Up => 0,
        Direction::Down => 1,
        Direction::Left => 2,
        Direction::Right => 3,
    }
}

#[cfg(test)]
mod tests {
    use crustank_core::TILE;
    use crustank_tanks::{FIELD_TILES, TANK_SPEED};

    use super::*;

    const RIGHT: i32 = 3;
    const NONE: i32 = -1;

    fn open_field() -> Game {
        Game::new(FIELD_TILES)
    }

    #[test]
    fn game_takes_the_world_size_from_outside() {
        let size = 4 * FIELD_TILES;
        let mut game = Game::new(size);
        game.put_tank(1, 0, 0, 0);

        for _ in 0..1000 {
            game.step(1, RIGHT);
        }

        assert_eq!(game.tank_x(1), size * TILE - 2 * TILE);
    }

    #[test]
    fn step_moves_the_tank_by_core_rules() {
        let mut game = open_field();
        game.put_tank(1, 2 * TILE, 2 * TILE, 0);

        game.step(1, RIGHT);

        assert_eq!(game.tank_x(1), 2 * TILE + TANK_SPEED);
        assert_eq!(game.tank_y(1), 2 * TILE);
        assert_eq!(game.tank_direction(1), RIGHT);
    }

    #[test]
    fn step_without_direction_keeps_the_tank() {
        let mut game = open_field();
        game.put_tank(1, 2 * TILE, 2 * TILE, 0);

        game.step(1, NONE);

        assert_eq!(game.tank_x(1), 2 * TILE);
    }

    #[test]
    fn tank_stops_at_a_wall_set_from_outside() {
        let mut game = open_field();
        game.put_tank(1, 2 * TILE, 2 * TILE, 0);
        let wall_column = 6;
        game.set_tile((2 * FIELD_TILES + wall_column) as usize, 2);

        for _ in 0..100 {
            game.step(1, RIGHT);
        }

        assert_eq!(game.tank_x(1), wall_column * TILE - 2 * TILE);
    }

    #[test]
    fn tank_stops_at_another_tank() {
        let mut game = open_field();
        game.put_tank(1, 2 * TILE, 2 * TILE, 0);
        game.put_tank(2, 8 * TILE, 2 * TILE, 0);

        for _ in 0..100 {
            game.step(1, RIGHT);
        }

        assert_eq!(game.tank_x(1), 8 * TILE - 2 * TILE);
        assert_eq!(game.tank_x(2), 8 * TILE);
    }

    #[test]
    fn unknown_tank_reads_as_minus_one() {
        let game = open_field();

        assert_eq!(game.tank_x(9), -1);
    }
}
