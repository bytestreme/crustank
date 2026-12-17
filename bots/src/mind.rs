use crustank_pilot::{Decision, hunter::Hunter, sight::Sight, wanderer::Wanderer};
use crustank_protocol::{Input, ServerMessage};

use crate::{
    feed::{Feed, wire_direction},
    net::NetPilot,
};

pub trait Mind: Send {
    fn name(&self) -> &'static str;
    fn hear(&mut self, message: ServerMessage);
    fn act(&mut self, sequence: u32) -> Input;
    fn score(&self) -> u32;
    fn is_alive(&self) -> bool;
}

pub enum Pilot {
    Wanderer(Wanderer),
    Hunter(Box<Hunter>),
    Net(Box<NetPilot>),
}

impl Pilot {
    fn decide(&mut self, sight: &Sight) -> Decision {
        match self {
            Self::Wanderer(wanderer) => wanderer.decide(),
            Self::Hunter(hunter) => hunter.decide(sight),
            Self::Net(pilot) => pilot.decide(sight),
        }
    }
}

pub struct Gunner {
    feed: Feed,
    pilot: Pilot,
}

impl Gunner {
    pub fn new(pilot: Pilot) -> Self {
        Self {
            feed: Feed::new(),
            pilot,
        }
    }
}

impl Mind for Gunner {
    fn name(&self) -> &'static str {
        match self.pilot {
            Pilot::Wanderer(_) => "random",
            Pilot::Hunter(_) => "hunter",
            Pilot::Net(_) => "neural",
        }
    }

    fn hear(&mut self, message: ServerMessage) {
        self.feed.apply(message);
    }

    fn act(&mut self, sequence: u32) -> Input {
        let decision = self.pilot.decide(&self.feed.sight);
        self.feed.sent(decision.fire);
        Input {
            seen_tick: if decision.fire {
                self.feed.sight.tick
            } else {
                0
            },
            ..input(decision, sequence)
        }
    }

    fn score(&self) -> u32 {
        self.feed.score
    }

    fn is_alive(&self) -> bool {
        self.feed.sight.own().is_some()
    }
}

pub fn input(decision: Decision, sequence: u32) -> Input {
    Input {
        direction: decision
            .direction
            .map(|direction| wire_direction(direction) as i32),
        fire: decision.fire,
        sequence,
        seen_tick: 0,
    }
}
