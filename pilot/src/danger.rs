use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crustank_bombers::{BLAST_TICKS, Blast, Bomb, Cell};
use crustank_core::{Map, Tile};

pub const FOREVER: u64 = u64::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub from: u64,
    pub until: u64,
}

#[derive(Debug, Default)]
pub struct Danger {
    flames: BTreeMap<Cell, Vec<Window>>,
    blocked: BTreeMap<Cell, u64>,
}

impl Danger {
    pub fn of<'a>(map: &Map, bombs: &[Bomb], blasts: impl IntoIterator<Item = &'a Blast>) -> Self {
        let mut danger = Self::default();
        for blast in blasts {
            danger.burn(blast, 0);
        }

        let mut waiting = bombs.to_vec();
        waiting.sort_by_key(|bomb| bomb.explodes_at);
        let mut broken = BTreeSet::new();
        while let Some(tick) = waiting.first().map(|bomb| bomb.explodes_at) {
            let mut lit: VecDeque<Bomb> = waiting
                .extract_if(.., |bomb| bomb.explodes_at <= tick)
                .collect();
            let mut breaking = Vec::new();
            while let Some(bomb) = lit.pop_front() {
                let tile = |cell: Cell| match map.cell(cell.0, cell.1) {
                    Some(Tile::Brick) if broken.contains(&cell) => Some(Tile::Empty),
                    tile => tile,
                };
                let blast = Blast::of(0, &bomb, tile, tick + BLAST_TICKS);
                lit.extend(waiting.extract_if(.., |other| blast.covers(other.cell)));
                breaking.extend(
                    blast
                        .cells()
                        .filter(|&cell| tile(cell) == Some(Tile::Brick)),
                );
                danger.blocked.insert(bomb.cell, tick);
                danger.burn(&blast, tick);
            }
            broken.extend(breaking);
        }
        danger
    }

    fn burn(&mut self, blast: &Blast, from: u64) {
        for cell in blast.cells() {
            let flame = Window {
                from,
                until: blast.ends_at,
            };
            self.flames.entry(cell).or_default().push(flame);
        }
    }

    pub fn explodes_at(&self, cell: Cell) -> Option<u64> {
        self.blocked.get(&cell).copied()
    }

    pub fn is_safe_from(&self, cell: Cell, tick: u64) -> bool {
        self.flames
            .get(&cell)
            .is_none_or(|flames| flames.iter().all(|flame| flame.until <= tick))
    }

    pub fn burnt_out(&self, cell: Cell) -> u64 {
        let flames = self.flames.get(&cell).into_iter().flatten();
        flames.map(|flame| flame.until).max().unwrap_or(0)
    }

    pub fn stay(&self, cell: Cell, tick: u64) -> Window {
        let flames = self.flames.get(&cell).into_iter().flatten();
        let next = flames
            .filter(|flame| flame.until > tick)
            .map(|flame| flame.from)
            .min();
        Window {
            from: tick,
            until: next.unwrap_or(FOREVER).max(tick),
        }
    }

    pub fn entries(&self, cell: Cell) -> Vec<Window> {
        let free = self.blocked.get(&cell).copied().unwrap_or(0);
        let mut flames = self.flames.get(&cell).cloned().unwrap_or_default();
        flames.sort_by_key(|flame| flame.from);

        let mut windows = Vec::new();
        let mut from = free;
        for flame in flames {
            if flame.from > from {
                windows.push(Window {
                    from,
                    until: flame.from,
                });
            }
            from = from.max(flame.until);
        }
        windows.push(Window {
            from,
            until: FOREVER,
        });
        windows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bomb(cell: Cell, explodes_at: u64) -> Bomb {
        Bomb {
            id: 0,
            owner: 1,
            cell,
            range: 2,
            explodes_at,
        }
    }

    fn window(from: u64, until: u64) -> Window {
        Window { from, until }
    }

    #[test]
    fn flames_split_the_time_of_a_cell() {
        let map = Map::empty(20);
        let danger = Danger::of(&map, &[bomb((2, 2), 100), bomb((6, 2), 200)], []);

        assert_eq!(
            danger.entries((4, 2)),
            vec![
                window(0, 100),
                window(100 + BLAST_TICKS, 200),
                window(200 + BLAST_TICKS, FOREVER)
            ]
        );
        assert_eq!(danger.entries((3, 3)), vec![window(0, FOREVER)]);
        assert_eq!(danger.stay((4, 2), 150), window(150, 200));
        assert!(danger.is_safe_from((4, 2), 200 + BLAST_TICKS));
        assert!(!danger.is_safe_from((4, 2), 200));
    }

    #[test]
    fn bomb_in_the_way_opens_only_after_its_flames() {
        let map = Map::empty(20);
        let danger = Danger::of(&map, &[bomb((2, 2), 100)], []);

        assert_eq!(
            danger.entries((2, 2)),
            vec![window(100 + BLAST_TICKS, FOREVER)]
        );
        assert_eq!(danger.stay((2, 2), 30), window(30, 100));
    }

    #[test]
    fn chain_brings_the_second_explosion_forward() {
        let map = Map::empty(20);
        let danger = Danger::of(&map, &[bomb((2, 2), 100), bomb((4, 2), 170)], []);

        assert_eq!(danger.stay((6, 2), 0), window(0, 100));
        assert!(danger.is_safe_from((6, 2), 100 + BLAST_TICKS));
    }

    #[test]
    fn brick_hides_until_an_earlier_bomb_breaks_it() {
        let mut map = Map::empty(20);
        map.fill_cell(3, 2, Tile::Brick);
        let late = Danger::of(&map, &[bomb((2, 2), 100)], []);
        assert!(late.is_safe_from((4, 2), 0));

        let danger = Danger::of(&map, &[bomb((3, 1), 50), bomb((2, 2), 100)], []);

        assert_eq!(danger.stay((4, 2), 0), window(0, 100));
    }

    #[test]
    fn flames_that_burn_now_are_counted() {
        let map = Map::empty(20);
        let bomb = bomb((2, 2), 0);
        let tile = |cell: Cell| map.cell(cell.0, cell.1);
        let blast = Blast::of(1, &bomb, tile, 40);

        let danger = Danger::of(&map, &[], [&blast]);

        assert_eq!(danger.entries((3, 2)), vec![window(40, FOREVER)]);
        assert_eq!(danger.stay((3, 2), 30), window(30, 30));
    }
}
