use crustank_core::{Direction, TICK_RATE, TILE, Tile};
use crustank_tanks::{BULLET_SIZE, RELOAD_TICKS, TANK_SIZE};

use crate::{
    path::{self, Cell, DIRECTIONS},
    sight::{MUZZLE, Sight, Spot},
};

const SIDES: usize = DIRECTIONS.len();
const OWN: usize = SIDES + 1;
const ENEMY: usize = 2 + 4 + SIDES;
const ENEMIES: usize = 4 * ENEMY;
const THREATS: usize = 2 * SIDES;
const RAYS: usize = 2 * SIDES;
const ROUTE: usize = SIDES;
const WINDOW: i32 = 10;
const WALLS: usize = 2 * (WINDOW * WINDOW) as usize;

pub const OBSERVATION: usize = OWN + ENEMIES + THREATS + RAYS + ROUTE + WALLS;

const FAR: i32 = 16 * TILE;
const NEAR: i32 = 4 * TILE;
const LONG: i32 = TICK_RATE as i32;

pub type Observation = [f32; OBSERVATION];

pub fn observe(sight: &Sight) -> Option<Observation> {
    let me = sight.own()?;
    let mut enemies: Vec<(u32, Spot)> = sight.enemies().collect();
    enemies.sort_by_key(|&(_, enemy)| me.distance(enemy));
    let &(_, nearest) = enemies.first()?;

    let mut numbers = [0.0; OBSERVATION];
    let (own, rest) = numbers.split_at_mut(OWN);
    let (foes, rest) = rest.split_at_mut(ENEMIES);
    let (threats, rest) = rest.split_at_mut(THREATS);
    let (rays, rest) = rest.split_at_mut(RAYS);
    let (route, walls) = rest.split_at_mut(ROUTE);

    own[me.direction as usize] = 1.0;
    own[SIDES] = sight.reload as f32 / RELOAD_TICKS as f32;

    for (foe, &(id, enemy)) in foes.chunks_mut(ENEMY).zip(&enemies) {
        let (dx, dy) = (enemy.x - me.x, enemy.y - me.y);
        foe[0] = 1.0;
        foe[1] = share(dx, FAR);
        foe[2] = share(dy, FAR);
        foe[3] = share(dx, NEAR).clamp(-1.0, 1.0);
        foe[4] = share(dy, NEAR).clamp(-1.0, 1.0);
        foe[5] = share(sight.idle(id) as i32, LONG).min(1.0);
        foe[6 + enemy.direction as usize] = 1.0;
    }

    for &bullet in &sight.bullets {
        if let Some((side, distance, offset)) = threat(me, bullet) {
            let slot = &mut threats[2 * side as usize..][..2];
            if closeness(distance) > slot[0] {
                slot[0] = closeness(distance);
                slot[1] = share(offset, NEAR);
            }
        }
    }

    for direction in DIRECTIONS {
        let (brick, concrete) = walls_ahead(sight, me, direction);
        rays[2 * direction as usize] = brick.map_or(0.0, closeness);
        rays[2 * direction as usize + 1] = concrete.map_or(0.0, closeness);
    }

    if let Some(cells) = path::around_tanks(sight, me, Cell::under(nearest))
        && let Some(direction) = cells.get(1).and_then(|&next| cells[0].direction_to(next))
    {
        route[direction as usize] = 1.0;
    }

    let first_column = me.x.div_euclid(TILE) - (WINDOW - 2) / 2;
    let first_row = me.y.div_euclid(TILE) - (WINDOW - 2) / 2;
    for row in 0..WINDOW {
        for column in 0..WINDOW {
            let cell = 2 * (row * WINDOW + column) as usize;
            match sight.tile(first_column + column, first_row + row) {
                Tile::Empty => {}
                Tile::Brick => walls[cell] = 1.0,
                Tile::Concrete => walls[cell + 1] = 1.0,
            }
        }
    }
    Some(numbers)
}

fn share(value: i32, limit: i32) -> f32 {
    value as f32 / limit as f32
}

fn closeness(distance: i32) -> f32 {
    (1.0 - share(distance, FAR)).max(0.0)
}

fn threat(me: Spot, bullet: Spot) -> Option<(Direction, i32, i32)> {
    let across = |bullet: i32, tank: i32| bullet + BULLET_SIZE / 2 - (tank + TANK_SIZE / 2);
    let (side, distance, offset) = match bullet.direction {
        Direction::Down => (
            Direction::Up,
            me.y - (bullet.y + BULLET_SIZE),
            across(bullet.x, me.x),
        ),
        Direction::Up => (
            Direction::Down,
            bullet.y - (me.y + TANK_SIZE),
            across(bullet.x, me.x),
        ),
        Direction::Right => (
            Direction::Left,
            me.x - (bullet.x + BULLET_SIZE),
            across(bullet.y, me.y),
        ),
        Direction::Left => (
            Direction::Right,
            bullet.x - (me.x + TANK_SIZE),
            across(bullet.y, me.y),
        ),
    };
    (distance >= 0 && offset.abs() <= NEAR).then_some((side, distance, offset))
}

fn walls_ahead(sight: &Sight, me: Spot, direction: Direction) -> (Option<i32>, Option<i32>) {
    let edge = MUZZLE + BULLET_SIZE;
    let mut brick = None;
    for distance in (0..FAR).step_by(BULLET_SIZE as usize) {
        match sight.on_shot_line(me, direction, edge + distance) {
            Tile::Empty => {}
            Tile::Brick => brick = brick.or(Some(distance)),
            Tile::Concrete => return (brick, Some(distance)),
        }
    }
    (brick, None)
}

#[cfg(test)]
mod tests {
    use crustank_core::Map;

    use super::*;

    const THREATS_AT: usize = OWN + ENEMIES;
    const RAYS_AT: usize = THREATS_AT + THREATS;
    const ROUTE_AT: usize = RAYS_AT + RAYS;
    const WALLS_AT: usize = ROUTE_AT + ROUTE;

    fn spot(x: i32, y: i32, direction: Direction) -> Spot {
        Spot { x, y, direction }
    }

    fn sight() -> Sight {
        let mut sight = Sight::new(1, Map::empty(32));
        sight.tanks.insert(1, spot(80, 80, Direction::Left));
        sight.tanks.insert(2, spot(144, 72, Direction::Down));
        sight
    }

    fn put(sight: &mut Sight, column: i32, row: i32, tile: Tile) {
        sight.map.tiles[(row * 32 + column) as usize] = tile;
    }

    #[test]
    fn nothing_to_observe_without_both_tanks() {
        let mut dead = sight();
        dead.tanks.remove(&1);
        let mut alone = sight();
        alone.tanks.remove(&2);

        assert!(observe(&dead).is_none());
        assert!(observe(&alone).is_none());
    }

    #[test]
    fn own_state_and_enemy_position_are_relative() {
        let mut sight = sight();
        sight.reload = 15;
        sight.place(2, spot(140, 72, Direction::Down));
        sight.place(2, spot(144, 72, Direction::Down));
        sight.tick = 15;

        let seen = observe(&sight).unwrap();

        assert_eq!(seen[..OWN], [0.0, 0.0, 1.0, 0.0, 1.0]);
        assert_eq!(
            seen[OWN..OWN + ENEMY],
            [1.0, 0.5, -0.0625, 1.0, -0.25, 0.5, 0.0, 1.0, 0.0, 0.0]
        );
        assert!(seen[OWN + ENEMY..THREATS_AT].iter().all(|&one| one == 0.0));
    }

    #[test]
    fn four_nearest_enemies_are_listed_from_near_to_far() {
        let mut sight = sight();
        for (id, x) in [(3, 100), (4, 240), (5, 120), (6, 200)] {
            sight.tanks.insert(id, spot(x, 80, Direction::Up));
        }

        let seen = observe(&sight).unwrap();

        let dx: Vec<f32> = seen[OWN..THREATS_AT]
            .chunks(ENEMY)
            .map(|foe| foe[1] * FAR as f32)
            .collect();
        assert_eq!(dx, [20.0, 40.0, 64.0, 120.0]);
    }

    #[test]
    fn route_leads_around_concrete() {
        let route = |sight: &Sight| {
            let seen = observe(sight).unwrap();
            DIRECTIONS
                .into_iter()
                .filter(|&direction| seen[ROUTE_AT + direction as usize] == 1.0)
                .collect::<Vec<_>>()
        };
        let mut sight = sight();
        sight.tanks.insert(1, spot(80, 80, Direction::Right));
        sight.tanks.insert(2, spot(160, 80, Direction::Down));
        let straight = route(&sight);
        for row in 0..14 {
            put(&mut sight, 12, row, Tile::Concrete);
        }
        sight.tanks.insert(1, spot(80, 80, Direction::Down));
        let around = route(&sight);

        assert_eq!(straight, [Direction::Right]);
        assert_eq!(around, [Direction::Down]);
    }

    #[test]
    fn only_approaching_bullets_are_threats() {
        let mut sight = sight();
        sight.bullets = vec![
            spot(12, 86, Direction::Right),
            spot(44, 92, Direction::Right),
            spot(64, 86, Direction::Left),
            spot(90, 10, Direction::Up),
            spot(140, 130, Direction::Left),
        ];

        let seen = observe(&sight).unwrap();

        let left = 2 * Direction::Left as usize;
        let mut expected = [0.0; THREATS];
        expected[left] = 0.75;
        expected[left + 1] = 0.1875;
        assert_eq!(seen[THREATS_AT..RAYS_AT], expected);
    }

    #[test]
    fn rays_stop_at_concrete_and_remember_the_first_brick() {
        let mut sight = sight();
        put(&mut sight, 14, 10, Tile::Brick);
        put(&mut sight, 16, 11, Tile::Concrete);
        put(&mut sight, 18, 10, Tile::Brick);
        put(&mut sight, 14, 14, Tile::Brick);

        let seen = observe(&sight).unwrap();

        let ray = |direction: Direction| {
            let at = RAYS_AT + 2 * direction as usize;
            [seen[at], seen[at + 1]]
        };
        assert_eq!(ray(Direction::Right), [0.875, 0.75]);
        assert_eq!(ray(Direction::Left), [0.0, 0.375]);
    }

    #[test]
    fn window_is_centred_on_the_tank() {
        let mut sight = sight();
        put(&mut sight, 6, 6, Tile::Brick);
        put(&mut sight, 15, 15, Tile::Concrete);
        put(&mut sight, 5, 6, Tile::Brick);

        let walls = &observe(&sight).unwrap()[WALLS_AT..];

        assert_eq!(walls[0], 1.0);
        assert_eq!(walls[WALLS - 1], 1.0);
        assert_eq!(walls.iter().sum::<f32>(), 2.0);
    }
}
