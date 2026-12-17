use std::collections::VecDeque;

use crustank_bombers::{State, step};
use crustank_core::{Input, Inputs, Rng, TICK_RATE};
use crustank_pilot::{
    DECISION_TICKS, Decision,
    outlook::{OUTLOOK, survey},
    sapper::Sapper,
    wanderer::Wanderer,
    yard::Yard,
};
use rayon::prelude::*;

pub const NO_ADVICE: u8 = u8::MAX;

const UPGRADE: f32 = 0.1;
const LIFETIME: std::ops::Range<u64> = 60 * TICK_RATE..180 * TICK_RATE;
const LONGEST_DELAY: i32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Outside,
    Still,
    Wanderer,
    Planner,
}

impl Role {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "outside" => Some(Self::Outside),
            "still" => Some(Self::Still),
            "wanderer" => Some(Self::Wanderer),
            "planner" => Some(Self::Planner),
            _ => None,
        }
    }
}

pub struct Plan {
    pub size: i32,
    pub roles: Vec<Role>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Report {
    pub reward: f32,
    pub kills: u8,
    pub alive: bool,
    pub died: bool,
    pub steered: bool,
}

struct Seat {
    id: u32,
    role: Role,
    planner: Sapper,
    wanderer: Wanderer,
    held: Option<Decision>,
    delay: usize,
    seen: VecDeque<Yard>,
    unconfirmed: VecDeque<Decision>,
    totals: [u32; 3],
}

impl Seat {
    fn new(id: u32, role: Role, seed: u64, delay: usize, totals: [u32; 3]) -> Self {
        Self {
            id,
            role,
            planner: Sapper::new(seed),
            wanderer: Wanderer::new(seed),
            held: None,
            delay,
            seen: VecDeque::new(),
            unconfirmed: VecDeque::from(vec![Decision::default(); delay]),
            totals,
        }
    }

    fn look(&mut self, state: &State) {
        if matches!(self.role, Role::Outside | Role::Planner) {
            self.seen.push_back(Yard::of(state, self.id));
            while self.seen.len() > self.delay / 2 + 1 {
                self.seen.pop_front();
            }
        }
    }

    fn sent(&self) -> impl Iterator<Item = Decision> + '_ {
        self.unconfirmed.iter().copied()
    }

    fn survey(&self, into: &mut [f32]) -> bool {
        let yard = &self.seen[0];
        let outlook = yard
            .has_company()
            .then(|| survey(yard, self.sent()))
            .flatten();
        match outlook {
            Some(outlook) => into.copy_from_slice(&outlook),
            None => into.fill(0.0),
        }
        outlook.is_some()
    }

    fn advice(&mut self) -> u8 {
        let yard = &self.seen[0];
        if yard.own().is_none() {
            return NO_ADVICE;
        }
        let sent: Vec<Decision> = self.unconfirmed.iter().copied().collect();
        let mut decision = self.planner.decide(yard, sent.iter().copied());
        if decision.fire {
            let after = sent.into_iter().chain([decision]);
            decision.direction = self.planner.decide(yard, after).direction;
        }
        decision.action()
    }

    fn decide(&mut self) -> Decision {
        let decision = match self.role {
            Role::Still => Decision::default(),
            Role::Wanderer => self.wanderer.decide(),
            Role::Outside | Role::Planner => match &mut self.held {
                Some(held) => {
                    let decision = *held;
                    held.fire = false;
                    decision
                }
                None => {
                    let sent = self.unconfirmed.iter().copied();
                    self.planner.decide(&self.seen[0], sent)
                }
            },
        };
        self.unconfirmed.push_back(decision);
        let arrived = self.unconfirmed[self.delay / 2];
        self.unconfirmed.pop_front();
        arrived
    }
}

struct Arena {
    rng: Rng,
    plan: Plan,
    death: f32,
    state: State,
    seats: Vec<Seat>,
    age: u64,
    lifetime: u64,
    outside: Vec<usize>,
    steered: Vec<bool>,
}

impl Arena {
    fn new(seed: u64, plan: Plan, death: f32) -> Self {
        let outside: Vec<usize> = (0..plan.roles.len())
            .filter(|&seat| plan.roles[seat] == Role::Outside)
            .collect();
        let mut arena = Self {
            rng: Rng::new(seed),
            state: State::generated(0, plan.size),
            plan,
            death,
            seats: Vec::new(),
            age: 0,
            lifetime: 0,
            steered: vec![false; outside.len()],
            outside,
        };
        arena.restart();
        arena
    }

    fn restart(&mut self) {
        let count = self.plan.roles.len() as u32;
        self.state = State::generated(self.rng.next_u64(), self.plan.size);
        self.state.tick = self.rng.below(1 << 20) as u64;
        let first = self.rng.below(count as i32) as u32;
        for id in 0..count {
            self.state.add_bomber((first + id) % count + 1);
        }

        let old = std::mem::take(&mut self.seats);
        for (index, &role) in self.plan.roles.iter().enumerate() {
            let totals = old.get(index).map_or([0; 3], |seat| seat.totals);
            let delay = self.rng.below(LONGEST_DELAY + 1) as usize;
            let seed = self.rng.next_u64();
            self.seats
                .push(Seat::new(index as u32 + 1, role, seed, delay, totals));
        }
        for seat in &mut self.seats {
            seat.look(&self.state);
        }
        let spread = (LIFETIME.end - LIFETIME.start) as i32;
        self.age = 0;
        self.lifetime = LIFETIME.start + self.rng.below(spread) as u64;
    }

    fn observe(&mut self, into: &mut [f32]) {
        let seats = self.outside.iter().zip(&mut self.steered);
        for ((&seat, steered), into) in seats.zip(into.chunks_mut(OUTLOOK)) {
            *steered = self.seats[seat].survey(into);
        }
    }

    fn advice(&mut self) -> Vec<u8> {
        let seats = self.outside.iter();
        seats.map(|&seat| self.seats[seat].advice()).collect()
    }

    fn step(&mut self, actions: &[u8]) -> Vec<Report> {
        let mut reports = Vec::with_capacity(self.outside.len());
        for ((&seat, &steered), &action) in self.outside.iter().zip(&self.steered).zip(actions) {
            let seat = &mut self.seats[seat];
            seat.held = steered.then(|| Decision::from_action(action));
            reports.push(Report {
                alive: self.state.bombers.iter().any(|one| one.id == seat.id),
                steered,
                ..Report::default()
            });
        }
        for _ in 0..DECISION_TICKS {
            self.tick(&mut reports);
        }
        for report in &mut reports {
            if report.died {
                report.reward -= self.death;
            }
        }
        reports
    }

    fn tick(&mut self, reports: &mut [Report]) {
        let mut inputs = Inputs::new();
        for seat in &mut self.seats {
            let Decision { direction, fire } = seat.decide();
            let rewind = 0;
            let input = Input {
                direction,
                fire,
                rewind,
            };
            inputs.insert(seat.id, input);
        }
        let before = self.powers();
        let scores = self.state.scores.clone();

        step(&mut self.state, &inputs);
        self.age += 1;

        let after = self.powers();
        for (index, seat) in self.seats.iter_mut().enumerate() {
            seat.look(&self.state);
            let kills = self.state.scores[&seat.id] - scores[&seat.id];
            let died = before[index].is_some() && after[index].is_none();
            let is_own_fault = died && self.state.blasts.iter().all(|blast| blast.owner == seat.id);
            seat.totals[0] += kills;
            seat.totals[1] += u32::from(died);
            seat.totals[2] += u32::from(is_own_fault);
            let Ok(at) = self.outside.binary_search(&index) else {
                continue;
            };
            let gained = match (before[index], after[index]) {
                (Some(before), Some(after)) => after - before,
                _ => 0,
            };
            reports[at].kills += kills as u8;
            reports[at].died |= died;
            if reports[at].alive {
                reports[at].reward += kills as f32 + UPGRADE * gained as f32;
            }
        }
    }

    fn powers(&self) -> Vec<Option<i32>> {
        let mut powers = vec![None; self.seats.len()];
        for bomber in &self.state.bombers {
            let kit = bomber.kit;
            powers[bomber.id as usize - 1] = Some(kit.bombs as i32 + kit.range + kit.speed);
        }
        powers
    }
}

pub struct Arenas {
    arenas: Vec<Arena>,
    outside: usize,
}

impl Arenas {
    pub fn new(plans: Vec<Plan>, seed: u64, death: f32) -> Self {
        let mut seeds = Rng::new(seed);
        let arenas: Vec<Arena> = plans
            .into_iter()
            .map(|plan| Arena::new(seeds.next_u64(), plan, death))
            .collect();
        Self {
            outside: arenas.iter().map(|arena| arena.outside.len()).sum(),
            arenas,
        }
    }

    pub fn outside(&self) -> usize {
        self.outside
    }

    pub fn observations(&mut self) -> Vec<f32> {
        let mut all = vec![0.0; self.outside * OUTLOOK];
        let mut left = all.as_mut_slice();
        let mut parts = Vec::with_capacity(self.arenas.len());
        for arena in &mut self.arenas {
            let (part, rest) = left.split_at_mut(arena.outside.len() * OUTLOOK);
            parts.push((arena, part));
            left = rest;
        }
        parts
            .into_par_iter()
            .for_each(|(arena, part)| arena.observe(part));
        all
    }

    pub fn advice(&mut self) -> Vec<u8> {
        self.arenas
            .par_iter_mut()
            .flat_map_iter(Arena::advice)
            .collect()
    }

    pub fn step(&mut self, actions: &[u8]) -> Vec<Report> {
        let mut first = 0;
        let mut parts = Vec::with_capacity(self.arenas.len());
        for arena in &mut self.arenas {
            let last = first + arena.outside.len();
            parts.push((arena, &actions[first..last]));
            first = last;
        }
        parts
            .into_par_iter()
            .flat_map_iter(|(arena, actions)| arena.step(actions))
            .collect()
    }

    pub fn refresh(&mut self) {
        self.arenas
            .par_iter_mut()
            .filter(|arena| arena.age >= arena.lifetime)
            .for_each(Arena::restart);
    }

    pub fn totals(&self) -> Vec<[u32; 3]> {
        let seats = self.arenas.iter().flat_map(|arena| &arena.seats);
        seats.map(|seat| seat.totals).collect()
    }
}

#[cfg(test)]
mod tests {
    use crustank_pilot::ACTIONS;

    use super::*;

    fn plans(count: usize, roles: &[Role]) -> Vec<Plan> {
        let plan = || Plan {
            size: 32,
            roles: roles.to_vec(),
        };
        (0..count).map(|_| plan()).collect()
    }

    fn play(arenas: &mut Arenas, decisions: usize) -> Vec<Report> {
        let mut all = Vec::new();
        for _ in 0..decisions {
            arenas.observations();
            let advice = arenas.advice();
            let actions: Vec<u8> = advice
                .into_iter()
                .map(|action| if action == NO_ADVICE { 0 } else { action })
                .collect();
            assert!(actions.iter().all(|&action| action < ACTIONS));
            all.extend(arenas.step(&actions));
            arenas.refresh();
        }
        all
    }

    #[test]
    fn advised_seat_plays_about_as_well_as_the_planner() {
        let mut arenas = Arenas::new(plans(16, &[Role::Outside, Role::Planner]), 5, 1.0);
        play(&mut arenas, 2000);

        let totals = arenas.totals();
        let sum = |seat: usize, what: usize| -> u32 {
            totals
                .iter()
                .skip(seat)
                .step_by(2)
                .map(|one| one[what])
                .sum()
        };
        let (mine, its) = (sum(0, 0), sum(1, 0));
        assert!(mine + its > 50, "{mine} and {its}");
        assert!(mine * 3 > its, "{mine} against {its}");
        assert!(sum(0, 2) < mine + its, "{} own faults", sum(0, 2));
    }

    #[test]
    fn rewards_follow_kills_deaths_and_upgrades() {
        let mut arenas = Arenas::new(plans(8, &[Role::Outside, Role::Wanderer]), 7, 2.0);
        let reports = play(&mut arenas, 1500);

        let (mut upgrades, mut kills, mut deaths) = (0, 0, 0);
        for one in &reports {
            if !one.alive {
                assert_eq!(one.reward, 0.0);
                continue;
            }
            let extra = one.reward - f32::from(one.kills) + if one.died { 2.0 } else { 0.0 };
            assert!((0.0..=0.5).contains(&(extra + 1e-4)), "{one:?}");
            upgrades += usize::from(extra > 0.05);
            kills += usize::from(one.kills);
            deaths += usize::from(one.died);
        }
        assert!(upgrades > 20 && kills > 0 && deaths > 0);
    }

    #[test]
    fn same_seed_plays_the_same() {
        let run = || {
            let mut arenas = Arenas::new(plans(4, &[Role::Outside, Role::Planner]), 3, 1.0);
            play(&mut arenas, 300);
            (arenas.observations(), arenas.totals())
        };
        assert_eq!(run(), run());
    }
}
