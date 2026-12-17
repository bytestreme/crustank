use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use crustank_core::{Area, Inputs, Map};
use crustank_protocol::{self as protocol, Delta, Snapshot};

pub trait Rules: Send + 'static {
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
    fn update(&self, area: Area, seen: &mut Seen, delta: &mut Delta);
    fn show(&self, area: Area, snapshot: &mut Snapshot);
}

#[derive(Default)]
pub struct Seen {
    pub players: BTreeMap<u32, protocol::Tank>,
    pub things: BTreeSet<u32>,
}

pub struct Nothing;

impl Scene for Nothing {
    fn position(&self, _: u32) -> Option<(i32, i32)> {
        None
    }

    fn update(&self, _: Area, _: &mut Seen, _: &mut Delta) {}

    fn show(&self, _: Area, _: &mut Snapshot) {}
}
