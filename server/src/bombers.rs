use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use crustank_bombers::{BEST_KIT, Blast, Bomb, Bomber, CELL, Cell, Item, State, Upgrade, step};
use crustank_core::{Area, Grid, Inputs, Map};
use crustank_protocol::{self as protocol, Body, Delta, Snapshot};

use crate::{
    rules::{Rules, Scene, Seen},
    wire::direction,
};

const LONGEST_ARM: i32 = BEST_KIT.range * CELL;

impl Rules for State {
    const GAME: protocol::Game = protocol::Game::Bombers;
    const NAME: &'static str = "bombers";

    fn tick(&self) -> u64 {
        self.tick
    }

    fn map(&self) -> &Map {
        &self.map
    }

    fn scores(&self) -> &BTreeMap<u32, u32> {
        &self.scores
    }

    fn scene(&self) -> Arc<dyn Scene> {
        Arc::new(Maze::of(self))
    }

    fn join(&mut self, id: u32) {
        self.add_bomber(id);
    }

    fn leave(&mut self, id: u32) {
        self.remove_bomber(id);
    }

    fn restart(&mut self, map: Map) {
        self.start_over(map);
    }

    fn step(&mut self, inputs: &Inputs) {
        step(self, inputs);
    }
}

struct Maze {
    places: HashMap<u32, usize>,
    bombers: Layer<Bomber>,
    bombs: Layer<Bomb>,
    blasts: Layer<Blast>,
    items: Layer<Item>,
}

struct Layer<T> {
    things: Vec<T>,
    corner: fn(&T) -> (i32, i32),
    size: i32,
    grid: Grid,
}

impl<T: Clone> Layer<T> {
    fn new(field: i32, things: &[T], size: i32, corner: fn(&T) -> (i32, i32)) -> Self {
        Self {
            grid: Grid::new(field, things.iter().map(corner)),
            things: things.to_vec(),
            corner,
            size,
        }
    }

    fn within(&self, area: Area) -> impl Iterator<Item = &T> {
        area.candidates(&self.grid, self.size)
            .map(|index| &self.things[index])
            .filter(move |thing| {
                let (x, y) = (self.corner)(thing);
                area.touches(x, y, self.size)
            })
    }
}

impl Maze {
    fn of(state: &State) -> Self {
        let field = state.map.field();
        let bombers = state.bombers.iter().enumerate();
        Self {
            places: bombers.map(|(index, one)| (one.id, index)).collect(),
            bombers: Layer::new(field, &state.bombers, CELL, |one| (one.x, one.y)),
            bombs: Layer::new(field, &state.bombs, CELL, |bomb| corner(bomb.cell)),
            blasts: Layer::new(field, &state.blasts, 2 * LONGEST_ARM + CELL, |blast| {
                let (x, y) = corner(blast.cell);
                (x - LONGEST_ARM, y - LONGEST_ARM)
            }),
            items: Layer::new(field, &state.items, CELL, |item| corner(item.cell)),
        }
    }

    fn bomber(&self, id: u32) -> Option<&Bomber> {
        Some(&self.bombers.things[*self.places.get(&id)?])
    }

    fn kit(&self, id: u32) -> Option<protocol::Kit> {
        self.bomber(id).map(|bomber| protocol::Kit {
            bombs: bomber.kit.bombs,
            range: bomber.kit.range as u32,
            speed: bomber.kit.speed as u32,
        })
    }
}

impl Scene for Maze {
    fn position(&self, id: u32) -> Option<(i32, i32)> {
        self.bomber(id).map(|bomber| (bomber.x, bomber.y))
    }

    fn update(&self, me: u32, area: Area, seen: &mut Seen, delta: &mut Delta) {
        seen.bodies(self.bombers.within(area).map(body), delta);

        let kit = self.kit(me);
        if kit != seen.kit {
            delta.kit = kit;
            seen.kit = kit;
        }

        let mut visible = BTreeSet::new();
        let mut is_new = |id| visible.insert(id) && !seen.things.contains(&id);
        let bombs = self.bombs.within(area).filter(|one| is_new(one.id));
        delta.bombs.extend(bombs.map(bomb));
        let blasts = self.blasts.within(area).filter(|one| is_new(one.id));
        delta.blasts.extend(blasts.map(blast));
        let items = self.items.within(area).filter(|one| is_new(one.id));
        delta.items.extend(items.map(item));
        seen.things(visible, delta);
    }

    fn show(&self, me: u32, area: Area, snapshot: &mut Snapshot) {
        snapshot.bodies = self.bombers.within(area).map(body).collect();
        snapshot.kit = self.kit(me);
        snapshot.bombs = self.bombs.within(area).map(bomb).collect();
        snapshot.blasts = self.blasts.within(area).map(blast).collect();
        snapshot.items = self.items.within(area).map(item).collect();
    }
}

fn corner(cell: Cell) -> (i32, i32) {
    (cell.0 * CELL, cell.1 * CELL)
}

fn body(bomber: &Bomber) -> Body {
    Body {
        id: bomber.id,
        x: bomber.x as u32,
        y: bomber.y as u32,
        direction: direction(bomber.direction) as i32,
    }
}

fn bomb(bomb: &Bomb) -> protocol::Bomb {
    protocol::Bomb {
        id: bomb.id,
        cell_x: bomb.cell.0 as u32,
        cell_y: bomb.cell.1 as u32,
        range: bomb.range as u32,
        explodes_at: bomb.explodes_at as u32,
        owner: bomb.owner,
    }
}

fn blast(blast: &Blast) -> protocol::Blast {
    let [up, down, left, right] = blast.arms.map(|arm| arm as u32);
    protocol::Blast {
        id: blast.id,
        cell_x: blast.cell.0 as u32,
        cell_y: blast.cell.1 as u32,
        up,
        down,
        left,
        right,
        ends_at: blast.ends_at as u32,
    }
}

fn item(item: &Item) -> protocol::Item {
    let upgrade = match item.upgrade {
        Upgrade::Bomb => protocol::Upgrade::Bomb,
        Upgrade::Range => protocol::Upgrade::Range,
        Upgrade::Speed => protocol::Upgrade::Speed,
    };
    protocol::Item {
        id: item.id,
        cell_x: item.cell.0 as u32,
        cell_y: item.cell.1 as u32,
        upgrade: upgrade as i32,
    }
}

#[cfg(test)]
mod tests {
    use crustank_bombers::{FIRST_KIT, FUSE_TICKS};
    use crustank_core::Input;

    use super::*;

    const ME: u32 = 1;

    fn field() -> State {
        let mut state = State::with_map(Map::empty(128), vec![(400, 400)], 1);
        state.add_bomber(ME);
        state
    }

    fn look(state: &State, seen: &mut Seen) -> Delta {
        let maze = Maze::of(state);
        let (x, y) = maze.position(ME).unwrap_or((400, 400));
        let mut delta = Delta::default();
        maze.update(ME, Area::around(x, y, 1024), seen, &mut delta);
        delta
    }

    fn fire() -> Inputs {
        let input = Input {
            direction: None,
            fire: true,
            rewind: 0,
        };
        Inputs::from([(ME, input)])
    }

    #[test]
    fn bomb_is_announced_once_and_turns_into_a_blast() {
        let mut state = field();
        let mut seen = Seen::default();
        step(&mut state, &fire());

        let placed = look(&state, &mut seen);
        let burning = look(&state, &mut seen);
        for _ in 0..FUSE_TICKS {
            step(&mut state, &Inputs::new());
        }
        let exploded = look(&state, &mut seen);

        let [bomb] = placed.bombs.as_slice() else {
            panic!("one bomb is in sight");
        };
        assert_eq!((bomb.cell_x, bomb.cell_y), (25, 25));
        assert_eq!(u64::from(bomb.explodes_at), FUSE_TICKS);
        assert!(burning.bombs.is_empty() && burning.gone_things.is_empty());
        assert_eq!(exploded.gone_things, vec![bomb.id]);
        assert_eq!(exploded.blasts.len(), 1);
        assert_eq!(exploded.gone_bodies, vec![ME]);
    }

    #[test]
    fn kit_is_told_to_its_owner_when_it_changes() {
        let mut state = field();
        let mut seen = Seen::default();

        let first = look(&state, &mut seen);
        let same = look(&state, &mut seen);
        state.bombers[0].kit.range += 1;
        let better = look(&state, &mut seen);

        assert_eq!(first.kit.map(|kit| kit.range), Some(FIRST_KIT.range as u32));
        assert_eq!(same.kit, None);
        assert_eq!(
            better.kit.map(|kit| kit.range),
            Some(FIRST_KIT.range as u32 + 1)
        );
    }

    #[test]
    fn long_flames_are_seen_from_afar_and_far_things_are_not() {
        let mut state = field();
        let blast = |id, cell| Blast {
            id,
            owner: 2,
            cell,
            arms: [0, 0, BEST_KIT.range, 0],
            ends_at: 99,
        };
        state.blasts = vec![blast(5, (40, 25)), blast(6, (60, 60))];
        state.items = vec![
            Item {
                id: 7,
                cell: (26, 25),
                upgrade: Upgrade::Speed,
            },
            Item {
                id: 8,
                cell: (50, 25),
                upgrade: Upgrade::Speed,
            },
        ];
        let mut snapshot = Snapshot::default();

        Maze::of(&state).show(ME, Area::around(400, 400, 1024), &mut snapshot);

        let blasts: Vec<u32> = snapshot.blasts.iter().map(|blast| blast.id).collect();
        let items: Vec<u32> = snapshot.items.iter().map(|item| item.id).collect();
        assert_eq!((blasts, items), (vec![5], vec![7]));
        assert!(snapshot.kit.is_some());
    }
}
