use crate::{BODY_SIZE, Grid, TILE};

pub const VIEW_TILES: i32 = 26;

const VIEW: i32 = VIEW_TILES * TILE;
const MARGIN: i32 = 6 * TILE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Area {
    pub fn around(x: i32, y: i32, field: i32) -> Self {
        let left = view_start(x, field) - MARGIN;
        let top = view_start(y, field) - MARGIN;
        Self {
            left,
            top,
            right: left + VIEW + 2 * MARGIN,
            bottom: top + VIEW + 2 * MARGIN,
        }
    }

    pub fn touches(&self, x: i32, y: i32, size: i32) -> bool {
        x < self.right && x + size > self.left && y < self.bottom && y + size > self.top
    }

    pub fn candidates(self, grid: &Grid, size: i32) -> impl Iterator<Item = usize> {
        grid.within(self.left - size, self.top - size, self.right, self.bottom)
    }
}

fn view_start(position: i32, field: i32) -> i32 {
    let centered = position + BODY_SIZE / 2 - VIEW / 2;
    centered.clamp(0, (field - VIEW).max(0))
}
