use crustank_bombers::{BEST_KIT, Blast, Bomb, Bomber, Cell, Kit, Upgrade};
use crustank_core::{Map, Tile};

use crate::{
    danger::Danger,
    routes::Routes,
    yard::{Foresight, Yard, bomb_of},
};

pub const MARGIN: u64 = 2;
const ITEM: i32 = 30;
const BRICK: i32 = 12;
const ENEMY: i32 = 20;
const ENEMY_PER_UPGRADE: i32 = 6;
const TRAP_REACH: i32 = 3;

pub struct Scene<'a> {
    pub yard: &'a Yard,
    pub foresight: Foresight,
    pub danger: Danger,
}

impl<'a> Scene<'a> {
    pub fn new(yard: &'a Yard, foresight: Foresight) -> Self {
        Self {
            danger: Danger::of(&yard.map, &foresight.all_bombs(), yard.blasts.values()),
            yard,
            foresight,
        }
    }

    pub fn routes(&self, margin: u64) -> Routes {
        let Foresight { tick, me, .. } = &self.foresight;
        Routes::explore(&self.yard.map, &self.danger, me, *tick, margin)
    }

    pub fn with_my_bomb(&self) -> Self {
        let mut next = self.foresight.clone();
        next.bombs.push(bomb_of(&next.me, next.tick));
        next.tick += 1;
        Self::new(self.yard, next)
    }

    pub fn enemies(&self) -> impl Iterator<Item = &Bomber> {
        let me = self.yard.me;
        self.yard.bombers.values().filter(move |one| one.id != me)
    }

    pub fn traps_someone(&self) -> bool {
        let here = self.foresight.me.cell();
        let reach = self.foresight.me.kit.range + TRAP_REACH;
        let mut near = self
            .enemies()
            .filter(|enemy| distance(enemy.cell(), here) <= reach)
            .peekable();
        if near.peek().is_none() {
            return false;
        }
        let after = self.with_my_bomb();
        let is_lost = |enemy: &Bomber, scene: &Self| {
            let map = &scene.yard.map;
            let routes = Routes::explore(map, &scene.danger, enemy, scene.foresight.tick, 0);
            routes.nearest_refuge().is_none()
        };
        near.any(|enemy| is_lost(enemy, &after) && !is_lost(enemy, self))
            && after.routes(MARGIN).nearest_refuge().is_some()
    }

    fn blast_at(&self, cell: Cell) -> Blast {
        let bomb = Bomb {
            cell,
            ..bomb_of(&self.foresight.me, self.foresight.tick)
        };
        Blast::of(0, &bomb, |cell| tile(&self.yard.map, cell), 0)
    }

    fn bricks_of(&self, blast: &Blast) -> i32 {
        let bricks = blast
            .cells()
            .filter(|&cell| tile(&self.yard.map, cell) == Some(Tile::Brick))
            .filter(|&cell| self.danger.is_safe_from(cell, self.foresight.tick));
        bricks.count() as i32
    }

    pub fn bricks_around(&self, cell: Cell) -> i32 {
        self.bricks_of(&self.blast_at(cell))
    }

    pub fn worth_bombing(&self, cell: Cell) -> i32 {
        let blast = self.blast_at(cell);
        let bricks = self.bricks_of(&blast);
        let enemies = self
            .enemies()
            .filter(|enemy| blast.covers(enemy.cell()))
            .count() as i32;
        bricks * BRICK + enemies * (ENEMY + ENEMY_PER_UPGRADE * upgrades(self.foresight.me.kit))
    }

    pub fn worth_taking(&self, cell: Cell) -> i32 {
        let kit = self.foresight.me.kit;
        let items = self.yard.items.values().filter(|item| item.cell == cell);
        let useful = items.filter(|item| match item.upgrade {
            Upgrade::Bomb => kit.bombs < BEST_KIT.bombs,
            Upgrade::Range => kit.range < BEST_KIT.range,
            Upgrade::Speed => kit.speed < BEST_KIT.speed,
        });
        useful.count() as i32 * ITEM
    }
}

fn upgrades(kit: Kit) -> i32 {
    kit.bombs as i32 + kit.range + kit.speed - 5
}

pub fn tile(map: &Map, cell: Cell) -> Option<Tile> {
    map.cell(cell.0, cell.1)
}

pub fn distance(a: Cell, b: Cell) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}
