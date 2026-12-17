use std::collections::BTreeSet;

use crustank_bombers::{BEST_KIT, Bomber, CELL, Cell, Upgrade, is_free};
use crustank_core::Tile;

use crate::{
    ACTIONS, DECISION_TICKS, Decision,
    routes::Routes,
    scene::{MARGIN, Scene, tile},
    yard::{Yard, can_place},
};

pub const WINDOW: usize = 13;
pub const PLANES: usize = 12;
pub const NUMBERS: usize = 9;
pub const OUTLOOK: usize = PLANES * CELLS + NUMBERS + ACTIONS as usize;

const CELLS: usize = WINDOW * WINDOW;
const HORIZON: f32 = 90.0;
const HASTE: u64 = 1;

const CONCRETE: usize = 0;
const BRICK: usize = 1;
const BOMB: usize = 2;
const FIRE_STARTS: usize = 3;
const FIRE_ENDS: usize = 4;
const WALK: usize = 5;
const REFUGE: usize = 6;
const BRICKS: usize = 7;
const ITEMS: usize = 8;
const ENEMY: usize = 11;

pub type Outlook = [f32; OUTLOOK];

pub fn survey(yard: &Yard, sent: impl IntoIterator<Item = Decision>) -> Option<Outlook> {
    let scene = Scene::new(yard, yard.foresee(sent)?);
    let me = &scene.foresight.me;
    let tick = scene.foresight.tick;
    let here = me.cell();
    let may_place = can_place(me, &scene.foresight.bombs);

    let mut outlook = [0.0; OUTLOOK];
    let (planes, rest) = outlook.split_at_mut(PLANES * CELLS);
    let (numbers, safe) = rest.split_at_mut(NUMBERS);
    let mut paint = |plane: usize, cell: Cell, value: f32| {
        if let Some(index) = index_of(here, cell) {
            planes[plane * CELLS + index] = value;
        }
    };

    for cell in window(here) {
        match tile(&yard.map, cell) {
            Some(Tile::Empty) => {}
            Some(Tile::Brick) => paint(BRICK, cell, 1.0),
            Some(Tile::Concrete) | None => paint(CONCRETE, cell, 1.0),
        }
        if !scene.danger.is_safe_from(cell, tick) {
            let starts = scene.danger.stay(cell, tick).until;
            let ends = scene.danger.burnt_out(cell);
            paint(FIRE_STARTS, cell, soon(starts, tick));
            paint(FIRE_ENDS, cell, 1.0 - soon(ends, tick));
        }
    }
    for bomb in &scene.foresight.bombs {
        paint(BOMB, bomb.cell, 1.0);
    }
    for item in yard.items.values() {
        let plane = match item.upgrade {
            Upgrade::Bomb => ITEMS,
            Upgrade::Range => ITEMS + 1,
            Upgrade::Speed => ITEMS + 2,
        };
        paint(plane, item.cell, 1.0);
    }
    for enemy in scene.enemies() {
        paint(ENEMY, enemy.cell(), 1.0);
    }
    for stop in &scene.routes(MARGIN).stops {
        paint(WALK, stop.cell, soon(stop.arrival, tick));
        if stop.is_refuge() {
            paint(REFUGE, stop.cell, 1.0);
            paint(
                BRICKS,
                stop.cell,
                scene.bricks_around(stop.cell) as f32 / 4.0,
            );
        }
    }

    let placed = scene
        .foresight
        .bombs
        .iter()
        .filter(|bomb| bomb.owner == me.id);
    numbers.copy_from_slice(&[
        (me.x - here.0 * CELL) as f32 / CELL as f32,
        (me.y - here.1 * CELL) as f32 / CELL as f32,
        me.kit.bombs as f32 / BEST_KIT.bombs as f32,
        me.kit.range as f32 / BEST_KIT.range as f32,
        me.kit.speed as f32 / BEST_KIT.speed as f32,
        placed.count() as f32 / BEST_KIT.bombs as f32,
        f32::from(may_place),
        f32::from(may_place && scene.traps_someone()),
        scene.enemies().count() as f32 / 4.0,
    ]);

    let armed = may_place.then(|| scene.with_my_bomb());
    for action in 0..ACTIONS {
        let decision = Decision::from_action(action);
        let after = match (&armed, decision.fire) {
            (Some(armed), true) => Some(armed),
            (None, true) => None,
            (_, false) => Some(&scene),
        };
        let is_safe = after.is_some_and(|after| survives(after, decision));
        safe[action as usize] = f32::from(is_safe);
    }
    Some(outlook)
}

fn survives(scene: &Scene, decision: Decision) -> bool {
    let mut me = scene.foresight.me.clone();
    let first = scene.foresight.tick;
    for tick in first..first + DECISION_TICKS {
        walk(scene, &mut me, decision, tick);
        if scene.danger.stay(me.cell(), tick).until <= tick {
            return false;
        }
    }
    let map = &scene.yard.map;
    Routes::can_escape(map, &scene.danger, &me, first + DECISION_TICKS, HASTE)
}

fn walk(scene: &Scene, me: &mut Bomber, decision: Decision, tick: u64) {
    let Some(direction) = decision.direction else {
        return;
    };
    let bombs = scene.foresight.bombs.iter();
    let lying = bombs.filter(|bomb| bomb.explodes_at >= tick);
    let taken: BTreeSet<Cell> = lying.map(|bomb| bomb.cell).collect();
    me.walk(direction, |cell| is_free(&scene.yard.map, &taken, cell));
}

fn soon(at: u64, now: u64) -> f32 {
    (1.0 - at.saturating_sub(now) as f32 / HORIZON).max(0.0)
}

fn window(center: Cell) -> impl Iterator<Item = Cell> {
    let half = WINDOW as i32 / 2;
    let side = -half..=half;
    side.clone()
        .flat_map(move |y| side.clone().map(move |x| (center.0 + x, center.1 + y)))
}

fn index_of(center: Cell, cell: Cell) -> Option<usize> {
    let half = WINDOW as i32 / 2;
    let (x, y) = (cell.0 - center.0 + half, cell.1 - center.1 + half);
    let inside = 0..WINDOW as i32;
    (inside.contains(&x) && inside.contains(&y)).then_some((y * WINDOW as i32 + x) as usize)
}

#[cfg(test)]
mod tests {
    use crustank_bombers::{Bomb, FUSE_TICKS, Item};
    use crustank_core::{Direction, Map};

    use super::*;

    const ME: u32 = 1;
    const MIDDLE: Cell = (10, 10);

    fn yard() -> Yard {
        let mut yard = Yard::new(ME, Map::empty(40));
        yard.place(ME, MIDDLE.0 * CELL, MIDDLE.1 * CELL, Direction::Down);
        yard.tick = 100;
        yard
    }

    fn at(outlook: &Outlook, plane: usize, cell: Cell) -> f32 {
        outlook[plane * CELLS + index_of(MIDDLE, cell).unwrap()]
    }

    fn safe(outlook: &Outlook) -> Vec<bool> {
        let flags = &outlook[PLANES * CELLS + NUMBERS..];
        flags.iter().map(|&flag| flag == 1.0).collect()
    }

    #[test]
    fn nobody_home_nothing_to_see() {
        let mut yard = yard();
        yard.bombers.clear();
        assert!(survey(&yard, []).is_none());
    }

    #[test]
    fn things_are_painted_where_they_lie() {
        let mut yard = yard();
        yard.map.fill_cell(12, 10, Tile::Brick);
        yard.map.fill_cell(10, 8, Tile::Concrete);
        yard.place(2, 7 * CELL, 13 * CELL, Direction::Up);
        yard.items.insert(
            5,
            Item {
                id: 5,
                cell: (9, 9),
                upgrade: Upgrade::Range,
            },
        );

        let outlook = survey(&yard, []).unwrap();

        assert_eq!(at(&outlook, BRICK, (12, 10)), 1.0);
        assert_eq!(at(&outlook, CONCRETE, (10, 8)), 1.0);
        assert_eq!(at(&outlook, ENEMY, (7, 13)), 1.0);
        assert_eq!(at(&outlook, ITEMS + 1, (9, 9)), 1.0);
        assert_eq!(at(&outlook, BRICKS, (11, 10)), 0.25);
        assert_eq!(at(&outlook, WALK, MIDDLE), 1.0);
        assert!(at(&outlook, WALK, (11, 10)) > at(&outlook, WALK, (11, 11)));
        assert!(outlook.iter().all(|number| (0.0..=1.0).contains(number)));
    }

    #[test]
    fn action_that_leads_into_flames_is_marked() {
        let mut yard = yard();
        let (x, y) = (MIDDLE.0 * CELL, MIDDLE.1 * CELL - CELL / 4);
        yard.place(ME, x, y, Direction::Up);
        yard.bombs.insert(
            9,
            Bomb {
                id: 9,
                owner: 2,
                cell: (12, 9),
                range: 2,
                explodes_at: yard.tick + DECISION_TICKS,
            },
        );

        let safe = safe(&survey(&yard, []).unwrap());

        assert!(safe[0], "stay");
        assert!(!safe[1], "up, under the flames");
        assert!(safe[2], "down");
    }

    #[test]
    fn bomb_in_a_dead_end_is_marked_and_so_is_one_that_cannot_be_placed() {
        let mut yard = yard();
        for cell in [(9, 10), (10, 9), (10, 11), (12, 10), (11, 9), (11, 11)] {
            yard.map.fill_cell(cell.0, cell.1, Tile::Concrete);
        }
        let locked = safe(&survey(&yard, []).unwrap());
        assert!(locked[..5].iter().all(|&flag| flag));
        assert!(locked[5..].iter().all(|&flag| !flag));

        let mut yard = self::yard();
        let free = safe(&survey(&yard, []).unwrap());
        assert!(free[5..].iter().any(|&flag| flag));
        yard.bombs.insert(
            9,
            Bomb {
                id: 9,
                owner: ME,
                cell: (2, 2),
                range: 2,
                explodes_at: yard.tick + FUSE_TICKS,
            },
        );
        let busy = safe(&survey(&yard, []).unwrap());
        assert!(busy[5..].iter().all(|&flag| !flag));
    }
}
