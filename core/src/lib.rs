mod area;
mod grid;
mod map;
mod rng;
mod spawn;

use std::collections::BTreeMap;

pub use area::{Area, VIEW_TILES};
pub use grid::Grid;
pub use map::{Map, Tile};
pub use rng::Rng;
pub use spawn::pick_spawn;

pub const TICK_RATE: u64 = 30;
pub const TILE: i32 = 8;
pub const BODY_SIZE: i32 = 2 * TILE;
pub const MAX_REWIND: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

impl Direction {
    pub const ALL: [Self; 4] = [Self::Up, Self::Down, Self::Left, Self::Right];

    pub fn shift(self) -> (i32, i32) {
        match self {
            Self::Up => (0, -1),
            Self::Down => (0, 1),
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Input {
    pub direction: Option<Direction>,
    pub fire: bool,
    pub rewind: u32,
}

pub type Inputs = BTreeMap<u32, Input>;
