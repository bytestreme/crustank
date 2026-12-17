mod bombers;
mod tanks;

use crustank_core::{Direction, Tile};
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
pub fn body_size() -> i32 {
    crustank_core::BODY_SIZE
}

#[wasm_bindgen]
pub fn bullet_size() -> i32 {
    crustank_tanks::BULLET_SIZE
}

#[wasm_bindgen]
pub fn bullet_speed() -> i32 {
    crustank_tanks::BULLET_SPEED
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
