use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use crustank_core::{Area, Grid, Inputs, Map};
use crustank_protocol::{self as protocol, Delta, Snapshot};
use crustank_tanks::{BULLET_SIZE, Bullet, Crowd, State, TANK_SIZE, Tank, step};

use crate::{
    rules::{Rules, Scene, Seen},
    wire::direction,
};

impl Rules for State {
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
        let crowd = self.history.back().cloned().unwrap_or_default();
        Arc::new(Battle::new(self.map.field(), crowd, self.bullets.clone()))
    }

    fn join(&mut self, id: u32) {
        self.add_tank(id);
    }

    fn leave(&mut self, id: u32) {
        self.remove_tank(id);
    }

    fn restart(&mut self, map: Map) {
        self.start_over(map);
    }

    fn step(&mut self, inputs: &Inputs) {
        step(self, inputs);
    }
}

pub struct Battle {
    crowd: Arc<Crowd>,
    places: HashMap<u32, usize>,
    bullets: Vec<Bullet>,
    bullet_grid: Grid,
}

impl Battle {
    pub fn new(field: i32, crowd: Arc<Crowd>, bullets: Vec<Bullet>) -> Self {
        let positions = bullets.iter().map(|bullet| (bullet.x, bullet.y));
        let tanks = crowd.tanks.iter().enumerate();
        Self {
            bullet_grid: Grid::new(field, positions),
            places: tanks.map(|(index, tank)| (tank.id, index)).collect(),
            crowd,
            bullets,
        }
    }

    fn tanks(&self, area: Area) -> impl Iterator<Item = protocol::Tank> {
        area.candidates(&self.crowd.grid, TANK_SIZE)
            .map(|index| &self.crowd.tanks[index])
            .filter(move |tank| area.touches(tank.x, tank.y, TANK_SIZE))
            .map(tank)
    }

    fn bullets(&self, area: Area) -> impl Iterator<Item = &Bullet> {
        area.candidates(&self.bullet_grid, BULLET_SIZE)
            .map(|index| &self.bullets[index])
            .filter(move |bullet| area.touches(bullet.x, bullet.y, BULLET_SIZE))
    }
}

impl Scene for Battle {
    fn position(&self, id: u32) -> Option<(i32, i32)> {
        let tank = &self.crowd.tanks[*self.places.get(&id)?];
        Some((tank.x, tank.y))
    }

    fn update(&self, area: Area, seen: &mut Seen, delta: &mut Delta) {
        let mut visible = BTreeMap::new();
        for tank in self.tanks(area) {
            if seen.players.get(&tank.id) != Some(&tank) {
                delta.tanks.push(tank);
            }
            visible.insert(tank.id, tank);
        }
        for &id in seen.players.keys() {
            if !visible.contains_key(&id) {
                delta.gone_tanks.push(id);
            }
        }
        seen.players = visible;

        let mut visible = BTreeSet::new();
        for one in self.bullets(area) {
            if !seen.things.contains(&one.id) {
                delta.bullets.push(bullet(one));
            }
            visible.insert(one.id);
        }
        delta
            .gone_bullets
            .extend(seen.things.difference(&visible).copied());
        seen.things = visible;
    }

    fn show(&self, area: Area, snapshot: &mut Snapshot) {
        snapshot.tanks = self.tanks(area).collect();
        snapshot.bullets = self.bullets(area).map(bullet).collect();
    }
}

fn tank(tank: &Tank) -> protocol::Tank {
    protocol::Tank {
        id: tank.id,
        x: tank.x as u32,
        y: tank.y as u32,
        direction: direction(tank.direction) as i32,
    }
}

fn bullet(bullet: &Bullet) -> protocol::Bullet {
    protocol::Bullet {
        id: bullet.id,
        x: bullet.x as u32,
        y: bullet.y as u32,
        direction: direction(bullet.direction) as i32,
    }
}
