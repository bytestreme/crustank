pub mod danger;
pub mod hunter;
pub mod observation;
pub mod outlook;
pub mod path;
pub mod routes;
pub mod sapper;
mod scene;
pub mod sight;
pub mod wanderer;
pub mod yard;

use crustank_core::Direction;

pub const ACTIONS: u8 = 2 * TURNS;
pub const DECISION_TICKS: u64 = 4;

const TURNS: u8 = 5;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Decision {
    pub direction: Option<Direction>,
    pub fire: bool,
}

impl Decision {
    pub fn from_action(action: u8) -> Self {
        let direction = match action % TURNS {
            1 => Some(Direction::Up),
            2 => Some(Direction::Down),
            3 => Some(Direction::Left),
            4 => Some(Direction::Right),
            _ => None,
        };
        Self {
            direction,
            fire: action >= TURNS,
        }
    }

    pub fn action(self) -> u8 {
        let turn = self.direction.map_or(0, |direction| direction as u8 + 1);
        if self.fire { turn + TURNS } else { turn }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_is_a_turn_and_a_trigger() {
        let all: Vec<Decision> = (0..ACTIONS).map(Decision::from_action).collect();

        for (index, one) in all.iter().enumerate() {
            assert!(!all[..index].contains(one));
        }
        assert_eq!(Decision::from_action(0), Decision::default());
        assert!((0..ACTIONS).all(|action| Decision::from_action(action).action() == action));
        assert_eq!(Decision::from_action(4).direction, Some(Direction::Right));
        assert!(Decision::from_action(9).fire);
    }
}
