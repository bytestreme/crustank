use crate::TILE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tile {
    Empty,
    Brick,
    Concrete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Map {
    pub size: i32,
    pub tiles: Vec<Tile>,
}

impl Map {
    pub fn empty(size: i32) -> Self {
        Self {
            size,
            tiles: vec![Tile::Empty; (size * size) as usize],
        }
    }

    pub fn field(&self) -> i32 {
        self.size * TILE
    }

    pub fn contains(&self, x: i32, y: i32, size: i32) -> bool {
        let max = self.size * TILE - size;
        (0..=max).contains(&x) && (0..=max).contains(&y)
    }

    pub fn hits_wall(&self, x: i32, y: i32, size: i32) -> bool {
        let last = size - 1;
        for row in y / TILE..=(y + last) / TILE {
            for column in x / TILE..=(x + last) / TILE {
                if self.tiles[(row * self.size + column) as usize] != Tile::Empty {
                    return true;
                }
            }
        }
        false
    }

    pub fn strike(&mut self, x: i32, y: i32, size: i32) -> bool {
        let last = size - 1;
        let mut struck = false;
        for row in y / TILE..=(y + last) / TILE {
            for column in x / TILE..=(x + last) / TILE {
                let tile = &mut self.tiles[(row * self.size + column) as usize];
                if *tile != Tile::Empty {
                    struck = true;
                }
                if *tile == Tile::Brick {
                    *tile = Tile::Empty;
                }
            }
        }
        struck
    }

    pub fn cells(&self) -> i32 {
        self.size / 2
    }

    pub fn cell(&self, cell_x: i32, cell_y: i32) -> Option<Tile> {
        let inside = 0..self.cells();
        (inside.contains(&cell_x) && inside.contains(&cell_y))
            .then(|| self.tiles[(2 * cell_y * self.size + 2 * cell_x) as usize])
    }

    pub fn fill_cell(&mut self, cell_x: i32, cell_y: i32, tile: Tile) {
        for row in 2 * cell_y..2 * cell_y + 2 {
            for column in 2 * cell_x..2 * cell_x + 2 {
                self.tiles[(row * self.size + column) as usize] = tile;
            }
        }
    }
}
