use std::{
    fs::File,
    io::{BufReader, Read},
    path::Path,
    sync::Arc,
};

use crustank_core::Rng;
use crustank_pilot::{
    ACTIONS, DECISION_TICKS, Decision,
    hunter::Hunter,
    observation::{OBSERVATION, observe},
    outlook::{OUTLOOK, survey},
    sapper::Sapper,
    sight::Sight,
    yard::Yard,
};
use tract_onnx::prelude::*;

const PATIENCE_TICKS: u32 = 90;

type Chances = [f32; ACTIONS as usize];

#[derive(Clone)]
pub struct Net(Arc<TypedRunnableModel>);

impl Net {
    pub fn gunner() -> TractResult<Self> {
        Self::read(
            &mut &include_bytes!("../nets/champion.onnx")[..],
            OBSERVATION,
        )
    }

    pub fn bomber() -> TractResult<Self> {
        Self::read(&mut &include_bytes!("../nets/bomber.onnx")[..], OUTLOOK)
    }

    pub fn load_gunner(path: impl AsRef<Path>) -> TractResult<Self> {
        Self::read(&mut BufReader::new(File::open(path)?), OBSERVATION)
    }

    pub fn load_bomber(path: impl AsRef<Path>) -> TractResult<Self> {
        Self::read(&mut BufReader::new(File::open(path)?), OUTLOOK)
    }

    fn read(onnx: &mut dyn Read, inputs: usize) -> TractResult<Self> {
        let model = tract_onnx::onnx()
            .model_for_read(onnx)?
            .with_input_fact(0, f32::fact([1, inputs]).into())?
            .into_optimized()?
            .into_runnable()?;
        Ok(Self(model))
    }

    pub fn chances(&self, seen: &[f32]) -> TractResult<Chances> {
        let input = Tensor::from_shape(&[1, seen.len()], seen)?;
        let output = self.0.run(tvec!(input.into()))?;
        Ok(output[0]
            .try_as_plain_ram()?
            .as_slice::<f32>()?
            .try_into()?)
    }
}

pub struct NetPilot {
    net: Net,
    rng: Rng,
    scout: Hunter,
    held: Decision,
    next_at: u32,
}

impl NetPilot {
    pub fn new(net: Net, seed: u64) -> Self {
        Self {
            net,
            rng: Rng::new(seed),
            scout: Hunter::new(seed),
            held: Decision::default(),
            next_at: 0,
        }
    }

    pub fn decide(&mut self, sight: &Sight) -> Decision {
        let seen = observe(sight).filter(|_| !sitting_target(sight));
        let Some(seen) = seen else {
            self.next_at = 0;
            return self.scout.decide(sight);
        };
        if sight.tick >= self.next_at {
            let chances = self.net.chances(&seen).expect("net accepts an observation");
            self.held = Decision::from_action(pick(&chances, self.rng.below(1 << 20)));
            self.next_at = sight.tick + DECISION_TICKS as u32;
        }
        self.held
    }
}

pub struct BomberPilot {
    net: Net,
    rng: Rng,
    scout: Sapper,
    held: Decision,
    ticks_left: u64,
}

impl BomberPilot {
    pub fn new(net: Net, seed: u64) -> Self {
        Self {
            net,
            rng: Rng::new(seed),
            scout: Sapper::new(seed),
            held: Decision::default(),
            ticks_left: 0,
        }
    }

    pub fn decide(&mut self, yard: &Yard, sent: impl IntoIterator<Item = Decision>) -> Decision {
        if self.ticks_left > 0 {
            self.ticks_left -= 1;
            return Decision {
                fire: false,
                ..self.held
            };
        }
        if !yard.has_company() {
            return self.scout.decide(yard, sent);
        }
        let Some(seen) = survey(yard, sent) else {
            return Decision::default();
        };
        let chances = self.net.chances(&seen).expect("net accepts an outlook");
        self.held = Decision::from_action(pick(&chances, self.rng.below(1 << 20)));
        self.ticks_left = DECISION_TICKS - 1;
        self.held
    }
}

fn sitting_target(sight: &Sight) -> bool {
    let Some(me) = sight.own() else {
        return false;
    };
    sight
        .enemies()
        .min_by_key(|&(_, enemy)| me.distance(enemy))
        .is_some_and(|(id, _)| sight.idle(id) >= PATIENCE_TICKS)
}

fn pick(chances: &Chances, roll: i32) -> u8 {
    let mut left = roll as f32 / (1 << 20) as f32;
    for (action, chance) in chances.iter().enumerate() {
        if left < *chance {
            return action as u8;
        }
        left -= chance;
    }
    ACTIONS - 1
}

#[cfg(test)]
mod tests {
    use crustank_core::{Direction, Input, Inputs, Map, TICK_RATE};
    use crustank_pilot::sight::Spot;
    use crustank_tanks::{State, step};

    use super::*;

    const CHAMPION: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/nets/champion.onnx");

    fn sight(enemy: Option<(i32, i32)>) -> Sight {
        let mut sight = Sight::new(1, Map::empty(32));
        let spot = |x, y| Spot {
            x,
            y,
            direction: Direction::Right,
        };
        sight.tanks.insert(1, spot(80, 80));
        if let Some((x, y)) = enemy {
            sight.tanks.insert(2, spot(x, y));
        }
        sight
    }

    #[test]
    fn net_from_a_file_is_the_same_as_the_built_in_one() {
        let seen = observe(&sight(Some((130, 120)))).unwrap();

        let built_in = Net::gunner().unwrap().chances(&seen).unwrap();
        let from_file = Net::load_gunner(CHAMPION).unwrap().chances(&seen).unwrap();

        assert_eq!(built_in, from_file);
    }

    #[test]
    fn net_shoots_at_the_enemy_in_front_of_the_gun() {
        let net = Net::gunner().unwrap();

        let chances = net
            .chances(&observe(&sight(Some((130, 80)))).unwrap())
            .unwrap();

        let fire: f32 = chances[5..].iter().sum();
        assert!((chances.iter().sum::<f32>() - 1.0).abs() < 1e-4);
        assert!(fire > 0.9, "{chances:?}");
    }

    #[test]
    fn decision_is_held_for_as_long_as_in_training() {
        let mut pilot = NetPilot::new(Net::gunner().unwrap(), 1);
        let mut sight = sight(Some((130, 120)));

        let decisions: Vec<Decision> = (0..400)
            .map(|tick| {
                sight.tick = tick;
                pilot.decide(&sight)
            })
            .collect();

        let blocks = decisions.as_chunks::<{ DECISION_TICKS as usize }>().0;
        assert!(
            blocks
                .iter()
                .all(|block| block.iter().all(|one| one == &block[0]))
        );
        assert!(blocks.iter().any(|block| block[0] != blocks[0][0]));
    }

    #[test]
    fn without_enemies_in_sight_the_tank_patrols() {
        let mut pilot = NetPilot::new(Net::gunner().unwrap(), 1);

        let decision = pilot.decide(&sight(None));

        assert!(decision.direction.is_some());
    }

    fn look(sight: &mut Sight, state: &State) {
        sight.tick = state.tick as u32;
        sight.map.tiles.clone_from(&state.map.tiles);
        for tank in &state.tanks {
            let spot = Spot {
                x: tank.x,
                y: tank.y,
                direction: tank.direction,
            };
            sight.place(tank.id, spot);
            if tank.id == sight.me {
                sight.reload = tank.ready_at.saturating_sub(state.tick) as u32;
            }
        }
    }

    #[test]
    fn standing_enemy_is_always_reached() {
        let net = Net::gunner().unwrap();
        for map in [19, 41, 321, 391] {
            let mut state = State::generated(map, 32);
            state.add_tank(1);
            state.add_tank(2);
            let mut sight = Sight::new(2, state.map.clone());
            let mut pilot = NetPilot::new(net.clone(), map);

            let killed = (0..45 * TICK_RATE).any(|_| {
                look(&mut sight, &state);
                let decision = pilot.decide(&sight);
                let input = Input {
                    direction: decision.direction,
                    fire: decision.fire,
                    rewind: 0,
                };
                step(&mut state, &Inputs::from([(2, input)]));
                state.scores[&2] > 0
            });

            assert!(killed, "map {map}");
        }
    }

    #[test]
    fn action_is_picked_by_its_chance() {
        let mut chances = [0.0; ACTIONS as usize];
        chances[2] = 0.25;
        chances[7] = 0.75;

        let mut rng = Rng::new(1);
        let picks: Vec<u8> = (0..10_000)
            .map(|_| pick(&chances, rng.below(1 << 20)))
            .collect();

        let rare = picks.iter().filter(|&&action| action == 2).count();
        assert!(picks.iter().all(|action| [2, 7].contains(action)));
        assert!((2300..=2700).contains(&rare), "{rare}");
    }

    fn lone_bomber(seed: u64) -> crustank_bombers::State {
        let mut state = crustank_bombers::State::generated(seed, 64);
        state.add_bomber(1);
        state
    }

    #[test]
    fn bomber_net_never_picks_certain_death() {
        let net = Net::bomber().unwrap();
        let mut state = lone_bomber(3);
        crustank_bombers::step(
            &mut state,
            &Inputs::from([(
                1,
                Input {
                    direction: None,
                    fire: true,
                    rewind: 0,
                },
            )]),
        );
        for _ in 0..60 {
            crustank_bombers::step(&mut state, &Inputs::new());
        }

        let seen = survey(&Yard::of(&state, 1), []).unwrap();
        let chances = net.chances(&seen).unwrap();

        let safe = &seen[OUTLOOK - ACTIONS as usize..];
        let deadly: f32 = chances
            .iter()
            .zip(safe)
            .filter(|&(_, &safe)| safe == 0.0)
            .map(|(chance, _)| chance)
            .sum();
        assert!((chances.iter().sum::<f32>() - 1.0).abs() < 1e-4);
        assert!(safe.contains(&0.0), "{safe:?}");
        assert!(deadly < 1e-6 || !safe.contains(&1.0), "{chances:?}");
    }

    #[test]
    fn bomber_net_breaks_bricks_and_lives() {
        let net = Net::bomber().unwrap();
        for seed in 1..=3 {
            let mut state = lone_bomber(seed);
            let mut pilot = BomberPilot::new(net.clone(), seed);
            let mut broken = 0;
            for _ in 0..60 * TICK_RATE {
                let Decision { direction, fire } = pilot.decide(&Yard::of(&state, 1), []);
                let rewind = 0;
                let input = Input {
                    direction,
                    fire,
                    rewind,
                };
                let waiting = state.regrowth.len();
                crustank_bombers::step(&mut state, &Inputs::from([(1, input)]));
                broken += state.regrowth.len().saturating_sub(waiting);
                assert!(state.respawns.is_empty(), "seed {seed}");
            }
            assert!(broken > 10, "seed {seed}: {broken} bricks");
        }
    }
}
