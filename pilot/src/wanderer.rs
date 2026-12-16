use crustank_core::{Rng, TICK_RATE};

use crate::{Decision, path::DIRECTIONS};

const TICKS_PER_SHOT: i32 = 60;

pub struct Wanderer {
    rng: Rng,
    decision: Decision,
}

impl Wanderer {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        let direction = Some(DIRECTIONS[rng.below(4) as usize]);
        Self {
            rng,
            decision: Decision {
                direction,
                fire: false,
            },
        }
    }

    pub fn decide(&mut self) -> Decision {
        if self.rng.below(TICK_RATE as i32) == 0 {
            self.decision.direction = Some(DIRECTIONS[self.rng.below(4) as usize]);
        }
        self.decision.fire = self.rng.below(TICKS_PER_SHOT) == 0;
        self.decision
    }
}
