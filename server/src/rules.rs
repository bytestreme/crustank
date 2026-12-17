use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use crustank_core::{Area, Inputs, Map};
use crustank_protocol::{self as protocol, Body, Delta, Kit, Snapshot};

pub trait Rules: Send + 'static {
    const GAME: protocol::Game;
    const NAME: &'static str;

    fn tick(&self) -> u64;
    fn map(&self) -> &Map;
    fn scores(&self) -> &BTreeMap<u32, u32>;
    fn scene(&self) -> Arc<dyn Scene>;

    fn join(&mut self, id: u32);
    fn leave(&mut self, id: u32);
    fn restart(&mut self, map: Map);
    fn step(&mut self, inputs: &Inputs);
}

pub trait Scene: Send + Sync {
    fn position(&self, id: u32) -> Option<(i32, i32)>;
    fn update(&self, me: u32, area: Area, seen: &mut Seen, delta: &mut Delta);
    fn show(&self, me: u32, area: Area, snapshot: &mut Snapshot);
}

#[derive(Default)]
pub struct Seen {
    pub kit: Option<Kit>,
    pub things: BTreeSet<u32>,
    bodies: BTreeMap<u32, Body>,
}

impl Seen {
    pub fn bodies(&mut self, bodies: impl Iterator<Item = Body>, delta: &mut Delta) {
        let mut visible = BTreeMap::new();
        for body in bodies {
            if self.bodies.get(&body.id) != Some(&body) {
                delta.bodies.push(body);
            }
            visible.insert(body.id, body);
        }
        for &id in self.bodies.keys() {
            if !visible.contains_key(&id) {
                delta.gone_bodies.push(id);
            }
        }
        self.bodies = visible;
    }

    pub fn things(&mut self, visible: BTreeSet<u32>, delta: &mut Delta) {
        delta
            .gone_things
            .extend(self.things.difference(&visible).copied());
        self.things = visible;
    }
}

pub struct Nothing;

impl Scene for Nothing {
    fn position(&self, _: u32) -> Option<(i32, i32)> {
        None
    }

    fn update(&self, _: u32, _: Area, _: &mut Seen, _: &mut Delta) {}

    fn show(&self, _: u32, _: Area, _: &mut Snapshot) {}
}
