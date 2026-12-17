use std::collections::{BTreeMap, BTreeSet};

use crustank_bombers::{Blast, Bomb, Bomber, Cell, FIRST_KIT, FUSE_TICKS, Item, Kit, State};
use crustank_core::{Area, BODY_SIZE, Direction, Map};

use crate::{Decision, danger::Danger};

#[derive(Debug, Clone)]
pub struct Yard {
    pub me: u32,
    pub tick: u64,
    pub map: Map,
    pub kit: Kit,
    pub bombers: BTreeMap<u32, Bomber>,
    pub bombs: BTreeMap<u32, Bomb>,
    pub blasts: BTreeMap<u32, Blast>,
    pub items: BTreeMap<u32, Item>,
}

#[derive(Debug, Clone)]
pub struct Foresight {
    pub tick: u64,
    pub me: Bomber,
    pub bombs: Vec<Bomb>,
    pub spent: Vec<Bomb>,
}

impl Foresight {
    pub fn all_bombs(&self) -> Vec<Bomb> {
        [self.spent.as_slice(), &self.bombs].concat()
    }
}

impl Yard {
    pub fn new(me: u32, map: Map) -> Self {
        Self {
            me,
            tick: 0,
            map,
            kit: FIRST_KIT,
            bombers: BTreeMap::new(),
            bombs: BTreeMap::new(),
            blasts: BTreeMap::new(),
            items: BTreeMap::new(),
        }
    }

    pub fn of(state: &State, me: u32) -> Self {
        let mut yard = Self::new(me, state.map.clone());
        yard.tick = state.tick;
        let Some(own) = state.bombers.iter().find(|bomber| bomber.id == me) else {
            return yard;
        };
        yard.kit = own.kit;
        let area = Area::around(own.x, own.y, state.map.field());
        let is_seen = |x, y| area.touches(x, y, BODY_SIZE);
        let lies_near = |cell: Cell| is_seen(cell.0 * BODY_SIZE, cell.1 * BODY_SIZE);
        for bomber in state.bombers.iter().filter(|one| is_seen(one.x, one.y)) {
            yard.bombers.insert(bomber.id, bomber.clone());
        }
        for bomb in state.bombs.iter().filter(|bomb| lies_near(bomb.cell)) {
            yard.bombs.insert(bomb.id, bomb.clone());
        }
        for blast in state.blasts.iter().filter(|blast| lies_near(blast.cell)) {
            yard.blasts.insert(blast.id, blast.clone());
        }
        for item in state.items.iter().filter(|item| lies_near(item.cell)) {
            yard.items.insert(item.id, item.clone());
        }
        yard
    }

    pub fn place(&mut self, id: u32, x: i32, y: i32, direction: Direction) {
        let bomber = Bomber {
            id,
            x,
            y,
            direction,
            kit: FIRST_KIT,
        };
        self.bombers.insert(id, bomber);
    }

    pub fn own(&self) -> Option<Bomber> {
        let own = self.bombers.get(&self.me)?.clone();
        Some(Bomber {
            kit: self.kit,
            ..own
        })
    }

    pub fn has_company(&self) -> bool {
        self.bombers.keys().any(|&id| id != self.me)
    }

    pub fn foresee(&self, sent: impl IntoIterator<Item = Decision>) -> Option<Foresight> {
        let mut me = self.own()?;
        let mut tick = self.tick;
        let mut bombs = self.timed(self.bombs.values().cloned().collect());
        let mut spent = Vec::new();
        let mut items: Vec<&Item> = self.items.values().collect();
        for decision in sent {
            spent.extend(bombs.extract_if(.., |bomb| bomb.explodes_at < tick));
            if let Some(direction) = decision.direction {
                let taken: BTreeSet<Cell> = bombs.iter().map(|bomb| bomb.cell).collect();
                me.walk(direction, |cell| {
                    crustank_bombers::is_free(&self.map, &taken, cell)
                });
            }
            if decision.fire && can_place(&me, &bombs) {
                bombs.push(bomb_of(&me, tick));
                bombs = self.timed(bombs);
            }
            let here = me.cell();
            for item in items.extract_if(.., |item| item.cell == here) {
                me.kit.upgrade(item.upgrade);
            }
            tick += 1;
        }
        spent.extend(bombs.extract_if(.., |bomb| bomb.explodes_at < tick));
        Some(Foresight {
            tick,
            me,
            bombs,
            spent,
        })
    }

    fn timed(&self, mut bombs: Vec<Bomb>) -> Vec<Bomb> {
        let danger = Danger::of(&self.map, &bombs, []);
        for bomb in &mut bombs {
            bomb.explodes_at = danger.explodes_at(bomb.cell).unwrap_or(bomb.explodes_at);
        }
        bombs
    }
}

pub fn can_place(me: &Bomber, bombs: &[Bomb]) -> bool {
    let placed = bombs.iter().filter(|bomb| bomb.owner == me.id).count();
    placed < me.kit.bombs as usize && bombs.iter().all(|bomb| bomb.cell != me.cell())
}

pub fn bomb_of(me: &Bomber, tick: u64) -> Bomb {
    Bomb {
        id: 0,
        owner: me.id,
        cell: me.cell(),
        range: me.kit.range,
        explodes_at: tick + FUSE_TICKS,
    }
}
