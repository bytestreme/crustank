use crate::TILE;

const CELL: i32 = 8 * TILE;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grid {
    side: i32,
    starts: Vec<usize>,
    items: Vec<usize>,
}

impl Grid {
    pub fn new(field: i32, positions: impl Iterator<Item = (i32, i32)> + Clone) -> Self {
        let side = field / CELL + 1;
        let cell = |(x, y): (i32, i32)| (line(y, side) * side + line(x, side)) as usize;

        let mut starts = vec![0; (side * side) as usize + 1];
        for position in positions.clone() {
            starts[cell(position) + 1] += 1;
        }
        for index in 1..starts.len() {
            starts[index] += starts[index - 1];
        }

        let mut free = starts.clone();
        let mut items = vec![0; starts[starts.len() - 1]];
        for (index, position) in positions.enumerate() {
            let slot = &mut free[cell(position)];
            items[*slot] = index;
            *slot += 1;
        }
        Self {
            side,
            starts,
            items,
        }
    }

    pub fn within(
        &self,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    ) -> impl Iterator<Item = usize> {
        let columns = (line(left, self.side), line(right, self.side));
        let rows = line(top, self.side)..=line(bottom, self.side);
        rows.flat_map(move |row| {
            let from = self.starts[(row * self.side + columns.0) as usize];
            let to = self.starts[(row * self.side + columns.1) as usize + 1];
            self.items[from..to].iter().copied()
        })
    }
}

fn line(position: i32, side: i32) -> i32 {
    position.div_euclid(CELL).clamp(0, side - 1)
}
