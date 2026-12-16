use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::Duration,
};

use bytes::Bytes;
use crustank_core::{Area, BULLET_SIZE, Bullet, Crowd, Grid, TANK_SIZE, TILE, Tank, Tile};
use crustank_protocol::{self as protocol, Place, Team};

use crate::{game::Profile, wire};

pub const CHUNK_TILES: i32 = 16;

const CHUNK: i32 = CHUNK_TILES * TILE;
const TOP_PLACES: usize = 10;

#[derive(Default)]
pub struct World {
    pub tick: u64,
    pub size: i32,
    pub crowd: Arc<Crowd>,
    pub places: HashMap<u32, usize>,
    pub bullets: Vec<Bullet>,
    pub bullet_grid: Grid,
    pub tiles: Arc<Vec<Tile>>,
    pub chunk_versions: Arc<Vec<u32>>,
    pub acks: BTreeMap<u32, u32>,
    pub ranking: Arc<Ranking>,
    pub tick_time: Duration,
}

impl World {
    pub fn with_objects(mut self, crowd: Arc<Crowd>, bullets: Vec<Bullet>) -> Self {
        let positions = bullets.iter().map(|bullet| (bullet.x, bullet.y));
        self.bullet_grid = Grid::new(self.size * TILE, positions);
        self.places = crowd
            .tanks
            .iter()
            .enumerate()
            .map(|(index, tank)| (tank.id, index))
            .collect();
        self.crowd = crowd;
        self.bullets = bullets;
        self
    }
}

#[derive(Default)]
pub struct Ranking {
    pub version: u64,
    pub top: Vec<Place>,
    pub places: BTreeMap<u32, Place>,
    pub teams: Vec<Team>,
}

impl Ranking {
    pub fn new(
        version: u64,
        scores: &BTreeMap<u32, u32>,
        profiles: &BTreeMap<u32, Profile>,
    ) -> Self {
        let mut order: Vec<(u32, u32)> = scores.iter().map(|(&id, &score)| (id, score)).collect();
        order.sort_by_key(|&(id, score)| (std::cmp::Reverse(score), id));

        let mut ranking = Self {
            version,
            ..Self::default()
        };
        for (index, (id, score)) in order.into_iter().enumerate() {
            let profile = profiles.get(&id).copied().unwrap_or_default();
            let place = Place {
                place: index as u32 + 1,
                id,
                score,
                pilot: profile.pilot as i32,
                ping_ms: profile.ping_ms,
            };
            ranking.count_for_team(&place);
            if index < TOP_PLACES {
                ranking.top.push(place);
            }
            ranking.places.insert(id, place);
        }
        ranking
    }

    fn count_for_team(&mut self, place: &Place) {
        let team = match self.teams.iter_mut().find(|team| team.pilot == place.pilot) {
            Some(team) => team,
            None => {
                self.teams.push(Team {
                    pilot: place.pilot,
                    ..Team::default()
                });
                self.teams.last_mut().expect("a team was just added")
            }
        };
        team.players += 1;
        team.score += place.score;
    }
}

pub fn chunks_per_side(size: i32) -> i32 {
    (size + CHUNK_TILES - 1) / CHUNK_TILES
}

pub fn changed_chunks(before: &[Tile], after: &[Tile], size: i32) -> BTreeSet<usize> {
    let per_side = chunks_per_side(size);
    let mut changed = BTreeSet::new();
    for (index, (old, new)) in before.iter().zip(after).enumerate() {
        if old != new {
            let column = index as i32 % size / CHUNK_TILES;
            let row = index as i32 / size / CHUNK_TILES;
            changed.insert((row * per_side + column) as usize);
        }
    }
    changed
}

fn chunks_in(area: Area, size: i32) -> Vec<usize> {
    let per_side = chunks_per_side(size);
    let range = |from: i32, to: i32| (from / CHUNK).max(0)..=((to - 1) / CHUNK).min(per_side - 1);
    let mut chunks = Vec::new();
    for row in range(area.top, area.bottom) {
        for column in range(area.left, area.right) {
            chunks.push((row * per_side + column) as usize);
        }
    }
    chunks
}

pub struct Viewer {
    id: u32,
    known: Known,
    sent_ranking: Option<u64>,
    is_spectator: bool,
    shown_tick: Option<u64>,
    choked: u32,
}

impl Viewer {
    pub fn new(id: u32) -> Self {
        Self {
            id,
            known: Known::default(),
            sent_ranking: None,
            is_spectator: false,
            shown_tick: None,
            choked: 0,
        }
    }

    pub fn of_everything(field: i32) -> Self {
        let mut viewer = Self::new(0);
        viewer.known.area = Some(Area {
            left: 0,
            top: 0,
            right: field,
            bottom: field,
        });
        viewer.is_spectator = true;
        viewer
    }

    pub fn delta(&mut self, world: &World) -> Option<Bytes> {
        self.notice(world.tick);
        let mut delta = self.known.delta(world, self.id)?;
        delta.choked = self.choked;
        Some(wire::delta(delta))
    }

    pub fn snapshot(&mut self, world: &World) -> Option<Bytes> {
        self.notice(world.tick);
        let mut snapshot = self.known.snapshot(world, self.id)?;
        snapshot.choked = self.choked;
        Some(wire::snapshot(snapshot))
    }

    pub fn hold_back(&mut self) {
        self.choked += 1;
    }

    fn notice(&mut self, tick: u64) {
        if let Some(shown) = self.shown_tick.replace(tick) {
            self.choked += tick.saturating_sub(shown + 1) as u32;
        }
    }

    pub fn walls(&mut self, world: &World) -> Option<Bytes> {
        self.known.walls(world, self.id).map(wire::walls)
    }

    pub fn leaderboard(&mut self, world: &World) -> Option<Bytes> {
        let ranking = &world.ranking;
        let is_ranked = self.is_spectator || ranking.places.contains_key(&self.id);
        if self.sent_ranking == Some(ranking.version) || !is_ranked {
            return None;
        }
        self.sent_ranking = Some(ranking.version);
        Some(wire::leaderboard(ranking, self.id))
    }
}

#[derive(Default)]
pub struct Known {
    ack: u32,
    area: Option<Area>,
    tanks: BTreeMap<u32, protocol::Tank>,
    bullets: BTreeSet<u32>,
    chunks: BTreeMap<usize, u32>,
}

impl Known {
    pub fn delta(&mut self, world: &World, me: u32) -> Option<protocol::Delta> {
        let area = self.look(world, me)?;
        let mut delta = protocol::Delta {
            tick: world.tick as u32,
            ..Default::default()
        };
        if let Some(&ack) = world.acks.get(&me)
            && ack != self.ack
        {
            delta.ack = ack;
            self.ack = ack;
        }
        self.add_tanks(world, area, &mut delta);
        self.add_bullets(world, area, &mut delta);
        delta.chunks = self.fresh_chunks(world, area);
        Some(delta)
    }

    pub fn snapshot(&mut self, world: &World, me: u32) -> Option<protocol::Snapshot> {
        let area = self.look(world, me)?;
        Some(protocol::Snapshot {
            tick: world.tick as u32,
            tanks: tanks_in(world, area).map(wire::tank).collect(),
            bullets: bullets_in(world, area).map(wire::bullet).collect(),
            ack: world.acks.get(&me).copied().unwrap_or_default(),
            choked: 0,
        })
    }

    pub fn walls(&mut self, world: &World, me: u32) -> Option<protocol::Walls> {
        let area = self.look(world, me)?;
        let chunks = self.fresh_chunks(world, area);
        (!chunks.is_empty()).then_some(protocol::Walls { chunks })
    }

    fn look(&mut self, world: &World, me: u32) -> Option<Area> {
        if let Some(&index) = world.places.get(&me) {
            let tank = &world.crowd.tanks[index];
            self.area = Some(Area::around(tank.x, tank.y, world.size * TILE));
        }
        self.area
    }

    fn add_tanks(&mut self, world: &World, area: Area, delta: &mut protocol::Delta) {
        let mut visible = BTreeMap::new();
        for tank in tanks_in(world, area).map(wire::tank) {
            if self.tanks.get(&tank.id) != Some(&tank) {
                delta.tanks.push(tank);
            }
            visible.insert(tank.id, tank);
        }
        for &id in self.tanks.keys() {
            if !visible.contains_key(&id) {
                delta.gone_tanks.push(id);
            }
        }
        self.tanks = visible;
    }

    fn add_bullets(&mut self, world: &World, area: Area, delta: &mut protocol::Delta) {
        let mut visible = BTreeSet::new();
        for bullet in bullets_in(world, area) {
            if !self.bullets.contains(&bullet.id) {
                delta.bullets.push(wire::bullet(bullet));
            }
            visible.insert(bullet.id);
        }
        for &id in self.bullets.difference(&visible) {
            delta.gone_bullets.push(id);
        }
        self.bullets = visible;
    }

    fn fresh_chunks(&mut self, world: &World, area: Area) -> Vec<protocol::Chunk> {
        let mut fresh = Vec::new();
        for index in chunks_in(area, world.size) {
            let version = world.chunk_versions[index];
            if self.chunks.get(&index) != Some(&version) {
                fresh.push(wire::chunk(&world.tiles, world.size, index));
                self.chunks.insert(index, version);
            }
        }
        fresh
    }
}

fn tanks_in(world: &World, area: Area) -> impl Iterator<Item = &Tank> {
    area.candidates(&world.crowd.grid, TANK_SIZE)
        .map(|index| &world.crowd.tanks[index])
        .filter(move |tank| area.touches(tank.x, tank.y, TANK_SIZE))
}

fn bullets_in(world: &World, area: Area) -> impl Iterator<Item = &Bullet> {
    area.candidates(&world.bullet_grid, BULLET_SIZE)
        .map(|index| &world.bullets[index])
        .filter(move |bullet| area.touches(bullet.x, bullet.y, BULLET_SIZE))
}

#[cfg(test)]
mod tests {
    use crustank_core::{Direction, VIEW_TILES};

    use crustank_protocol::Pilot;

    use super::*;

    const SIZE: i32 = 128;

    fn tank(id: u32, x: i32, y: i32) -> Tank {
        Tank {
            id,
            x,
            y,
            direction: Direction::Up,
            ready_at: 0,
        }
    }

    fn bullet(id: u32, x: i32, y: i32) -> Bullet {
        Bullet {
            id,
            owner: 99,
            x,
            y,
            direction: Direction::Right,
        }
    }

    fn world(tanks: Vec<Tank>) -> World {
        world_with_bullets(tanks, Vec::new())
    }

    fn world_with_bullets(tanks: Vec<Tank>, bullets: Vec<Bullet>) -> World {
        let chunks = chunks_per_side(SIZE) * chunks_per_side(SIZE);
        World {
            tick: 10,
            size: SIZE,
            tiles: Arc::new(vec![Tile::Empty; (SIZE * SIZE) as usize]),
            chunk_versions: Arc::new(vec![1; chunks as usize]),
            ..World::default()
        }
        .with_objects(Arc::new(Crowd::new(SIZE * TILE, tanks)), bullets)
    }

    fn ids(tanks: &[protocol::Tank]) -> Vec<u32> {
        tanks.iter().map(|tank| tank.id).collect()
    }

    #[test]
    fn nothing_is_sent_until_the_player_has_a_tank() {
        let world = world(vec![tank(2, 0, 0)]);

        assert!(Known::default().delta(&world, 1).is_none());
    }

    #[test]
    fn far_tanks_are_not_sent() {
        let world = world(vec![
            tank(1, 400, 400),
            tank(2, 450, 400),
            tank(3, 900, 900),
        ]);

        let delta = Known::default().delta(&world, 1).unwrap();

        assert_eq!(ids(&delta.tanks), vec![1, 2]);
    }

    #[test]
    fn area_follows_the_camera_at_the_world_edge() {
        let visible_on_screen = VIEW_TILES * TILE - TANK_SIZE;
        let world = world(vec![tank(1, 0, 0), tank(2, visible_on_screen, 0)]);

        let delta = Known::default().delta(&world, 1).unwrap();

        assert_eq!(ids(&delta.tanks), vec![1, 2]);
    }

    #[test]
    fn standing_tank_is_sent_once_and_moving_tank_again() {
        let mut known = Known::default();
        known.delta(&world(vec![tank(1, 400, 400), tank(2, 450, 400)]), 1);

        let quiet = known
            .delta(&world(vec![tank(1, 400, 400), tank(2, 450, 400)]), 1)
            .unwrap();
        let moved = known
            .delta(&world(vec![tank(1, 400, 400), tank(2, 452, 400)]), 1)
            .unwrap();

        assert!(quiet.tanks.is_empty());
        assert_eq!(ids(&moved.tanks), vec![2]);
    }

    #[test]
    fn tank_that_left_the_area_is_gone_and_comes_back_whole() {
        let mut known = Known::default();
        known.delta(&world(vec![tank(1, 400, 400), tank(2, 450, 400)]), 1);

        let left = known
            .delta(&world(vec![tank(1, 400, 400), tank(2, 900, 400)]), 1)
            .unwrap();
        let back = known
            .delta(&world(vec![tank(1, 400, 400), tank(2, 450, 400)]), 1)
            .unwrap();

        assert_eq!(left.gone_tanks, vec![2]);
        assert_eq!(ids(&back.tanks), vec![2]);
    }

    #[test]
    fn dead_player_keeps_watching_the_same_place() {
        let mut known = Known::default();
        known.delta(&world(vec![tank(1, 400, 400), tank(2, 450, 400)]), 1);

        let delta = known
            .delta(&world(vec![tank(2, 452, 400), tank(3, 900, 900)]), 1)
            .unwrap();

        assert_eq!(delta.gone_tanks, vec![1]);
        assert_eq!(ids(&delta.tanks), vec![2]);
    }

    #[test]
    fn last_accepted_command_is_sent_once_and_only_to_its_player() {
        let mut known = Known::default();
        let mut world = world(vec![tank(1, 400, 400)]);
        world.acks = BTreeMap::from([(1, 41), (2, 77)]);

        let first = known.delta(&world, 1).unwrap();
        let repeated = known.delta(&world, 1).unwrap();
        world.acks.insert(1, 44);
        let next = known.delta(&world, 1).unwrap();

        assert_eq!(first.ack, 41);
        assert_eq!(repeated.ack, 0);
        assert_eq!(next.ack, 44);
    }

    #[test]
    fn bullet_is_announced_once_and_then_only_its_end() {
        let mut known = Known::default();
        let first = world_with_bullets(vec![tank(1, 400, 400)], vec![bullet(7, 420, 406)]);
        let second = world_with_bullets(vec![tank(1, 400, 400)], vec![bullet(7, 426, 406)]);
        let third = world(vec![tank(1, 400, 400)]);

        let appeared = known.delta(&first, 1).unwrap();
        let flying = known.delta(&second, 1).unwrap();
        let ended = known.delta(&third, 1).unwrap();

        assert_eq!(appeared.bullets.len(), 1);
        assert!(flying.bullets.is_empty());
        assert!(flying.gone_bullets.is_empty());
        assert_eq!(ended.gone_bullets, vec![7]);
    }

    #[test]
    fn chunks_are_sent_once_until_they_change() {
        let mut known = Known::default();
        let mut world = world(vec![tank(1, 400, 400)]);

        let first = known.delta(&world, 1).unwrap();
        let second = known.delta(&world, 1).unwrap();
        let changed = first.chunks[0].index as usize;
        let mut versions = world.chunk_versions.to_vec();
        versions[changed] += 1;
        world.chunk_versions = Arc::new(versions);
        let third = known.delta(&world, 1).unwrap();

        assert!(!first.chunks.is_empty());
        assert!(first.chunks.len() <= 16);
        assert!(second.chunks.is_empty());
        assert_eq!(third.chunks.len(), 1);
        assert_eq!(third.chunks[0].index as usize, changed);
    }

    #[test]
    fn skipped_ticks_are_counted_as_choked() {
        let mut viewer = Viewer::new(1);
        let mut world = world(vec![tank(1, 0, 0)]);
        for tick in [10, 11, 14, 15] {
            world.tick = tick;
            viewer.delta(&world);
        }
        assert_eq!(viewer.choked, 2);

        viewer.hold_back();

        assert_eq!(viewer.choked, 3);
    }

    #[test]
    fn spectator_sees_the_whole_big_world_and_the_board() {
        let far = (SIZE - 2) * TILE;
        let mut world = world(vec![tank(1, 0, 0), tank(2, far, far)]);
        world.ranking = Arc::new(Ranking::new(
            1,
            &BTreeMap::from([(1, 3), (2, 5)]),
            &BTreeMap::new(),
        ));
        let mut viewer = Viewer::of_everything(SIZE * TILE);

        let snapshot = viewer.known.snapshot(&world, 0).unwrap();
        let walls = viewer.known.walls(&world, 0).unwrap();

        assert_eq!(snapshot.tanks.len(), 2);
        assert_eq!(
            walls.chunks.len(),
            ((SIZE / CHUNK_TILES) * (SIZE / CHUNK_TILES)) as usize
        );
        assert!(viewer.leaderboard(&world).is_some());
        assert!(viewer.leaderboard(&world).is_none());
    }

    #[test]
    fn small_world_is_sent_whole() {
        let size = VIEW_TILES;
        let mut world = world(vec![tank(1, 0, 0)]);
        world.size = size;
        world.tiles = Arc::new(vec![Tile::Empty; (size * size) as usize]);

        let delta = Known::default().delta(&world, 1).unwrap();

        assert_eq!(delta.chunks.len(), 4);
    }

    #[test]
    fn changed_chunks_point_at_the_right_place() {
        let before = vec![Tile::Brick; (SIZE * SIZE) as usize];
        let mut after = before.clone();
        after[(17 * SIZE + 33) as usize] = Tile::Empty;

        let changed = changed_chunks(&before, &after, SIZE);

        assert_eq!(changed.into_iter().collect::<Vec<_>>(), vec![8 + 2]);
    }

    #[test]
    fn ranking_adds_up_teams() {
        let profile = |pilot| Profile { pilot, ping_ms: 0 };
        let scores = BTreeMap::from([(1, 4), (2, 3), (3, 5)]);
        let profiles = BTreeMap::from([
            (1, profile(Pilot::Neural)),
            (2, profile(Pilot::Hunter)),
            (3, profile(Pilot::Neural)),
        ]);

        let ranking = Ranking::new(1, &scores, &profiles);

        let team = |pilot: Pilot| ranking.teams.iter().find(|team| team.pilot() == pilot);
        assert_eq!(
            team(Pilot::Neural).map(|one| (one.players, one.score)),
            Some((2, 9))
        );
        assert_eq!(
            team(Pilot::Hunter).map(|one| (one.players, one.score)),
            Some((1, 3))
        );
        assert_eq!(ranking.places[&3].pilot(), Pilot::Neural);
    }

    #[test]
    fn ranking_orders_by_score_and_keeps_every_place() {
        let scores = (1..=30).map(|id| (id, id % 7)).collect();

        let ranking = Ranking::new(1, &scores, &BTreeMap::new());

        assert_eq!(ranking.top.len(), TOP_PLACES);
        assert_eq!((ranking.top[0].id, ranking.top[0].score), (6, 6));
        assert_eq!(ranking.places.len(), 30);
        assert_eq!(ranking.places[&6].place, 1);
        assert_eq!(ranking.places[&28].place, 30);
    }
}
