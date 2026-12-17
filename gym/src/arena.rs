use crustank_core::{Area, Input, Inputs, Rng, TICK_RATE, Tile, VIEW_TILES};
use crustank_pilot::{
    DECISION_TICKS, Decision,
    hunter::Hunter,
    observation::{OBSERVATION, Observation, observe},
    sight::{Sight, Spot},
    wanderer::Wanderer,
};
use crustank_tanks::{BULLET_SIZE, State, TANK_SIZE, step};
use rayon::prelude::*;

pub const WORLD_TILES: std::ops::RangeInclusive<i32> = 16..=256;
pub const DISCOUNT: f32 = 0.99;

const APPROACH: f32 = 0.3;
const HURRY: f32 = 0.005;
const TURN: f32 = 0.01;
const FARTHEST: i32 = VIEW_TILES * crustank_core::TILE;
const LIFETIME: std::ops::Range<u64> = 30 * TICK_RATE..180 * TICK_RATE;
const DELAYS: i32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Outside,
    Still,
    Wanderer,
    Hunter,
}

impl Role {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "outside" => Some(Self::Outside),
            "still" => Some(Self::Still),
            "wanderer" => Some(Self::Wanderer),
            "hunter" => Some(Self::Hunter),
            _ => None,
        }
    }
}

struct Wheel {
    scout: Hunter,
    held: Decision,
    chosen: Option<Decision>,
}

enum Pilot {
    Outside(Box<Wheel>),
    Still,
    Wanderer(Wanderer),
    Hunter(Box<Hunter>),
}

impl Pilot {
    fn new(role: Role, seed: u64) -> Self {
        match role {
            Role::Outside => Self::Outside(Box::new(Wheel {
                scout: Hunter::new(seed),
                held: Decision::default(),
                chosen: None,
            })),
            Role::Still => Self::Still,
            Role::Wanderer => Self::Wanderer(Wanderer::new(seed)),
            Role::Hunter => Self::Hunter(Box::new(Hunter::new(seed))),
        }
    }

    fn decide(&mut self, sight: &Sight, arrived: bool) -> Decision {
        match self {
            Self::Outside(wheel) => {
                match wheel.chosen {
                    Some(chosen) if arrived => wheel.held = chosen,
                    Some(_) => {}
                    None => wheel.held = wheel.scout.decide(sight),
                }
                wheel.held
            }
            Self::Still => Decision::default(),
            Self::Wanderer(wanderer) => wanderer.decide(),
            Self::Hunter(hunter) => hunter.decide(sight),
        }
    }
}

struct Seat {
    pilot: Pilot,
    sight: Sight,
    kills: u32,
    deaths: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Report {
    pub reward: f32,
    pub kills: u8,
    pub alive: bool,
    pub died: bool,
    pub steered: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    pub tiles: Vec<u8>,
    pub tanks: Vec<[i32; 4]>,
    pub bullets: Vec<[i32; 2]>,
}

impl Frame {
    fn of(state: &State) -> Self {
        let code = |tile: &Tile| match tile {
            Tile::Empty => 0,
            Tile::Brick => 1,
            Tile::Concrete => 2,
        };
        Self {
            tiles: state.map.tiles.iter().map(code).collect(),
            tanks: state
                .tanks
                .iter()
                .map(|tank| [tank.id as i32 - 1, tank.x, tank.y, tank.direction as i32])
                .collect(),
            bullets: state
                .bullets
                .iter()
                .map(|bullet| [bullet.x, bullet.y])
                .collect(),
        }
    }
}

pub struct Plan {
    pub size: i32,
    pub roles: Vec<Role>,
}

struct Arena {
    rng: Rng,
    plan: Plan,
    death: f32,
    state: State,
    seats: Vec<Seat>,
    delay: u64,
    age: u64,
    lifetime: u64,
    first: usize,
    outside: Vec<usize>,
    seen: Vec<Option<Observation>>,
    is_filmed: bool,
    film: Vec<Frame>,
}

impl Arena {
    fn new(seed: u64, plan: Plan, death: f32, first: usize) -> Self {
        let outside = (0..plan.roles.len())
            .filter(|&seat| plan.roles[seat] == Role::Outside)
            .collect();
        let mut arena = Self {
            rng: Rng::new(seed),
            state: State::generated(0, plan.size),
            plan,
            death,
            seats: Vec::new(),
            delay: 0,
            age: 0,
            lifetime: 0,
            first,
            outside,
            seen: Vec::new(),
            is_filmed: false,
            film: Vec::new(),
        };
        arena.restart();
        arena
    }

    fn restart(&mut self) {
        let count = self.plan.roles.len();
        self.state = State::generated(self.rng.next_u64(), self.plan.size);
        self.state.tick = self.rng.below(1 << 20) as u64;
        let mut order: Vec<u32> = (1..=count as u32).collect();
        for last in (1..count).rev() {
            order.swap(last, self.rng.below(last as i32 + 1) as usize);
        }
        for id in order {
            self.state.add_tank(id);
        }

        let old = std::mem::take(&mut self.seats);
        for (index, &role) in self.plan.roles.iter().enumerate() {
            self.seats.push(Seat {
                pilot: Pilot::new(role, self.rng.next_u64()),
                sight: Sight::new(index as u32 + 1, self.state.map.clone()),
                kills: old.get(index).map_or(0, |seat| seat.kills),
                deaths: old.get(index).map_or(0, |seat| seat.deaths),
            });
        }
        self.delay = self.rng.below(DELAYS) as u64;
        self.age = 0;
        self.lifetime =
            LIFETIME.start + self.rng.below((LIFETIME.end - LIFETIME.start) as i32) as u64;
        self.look();
        self.observe();
    }

    fn look(&mut self) {
        let field = self.state.map.field();
        for seat in &mut self.seats {
            let sight = &mut seat.sight;
            sight.tick = self.state.tick as u32;
            sight.reload = 0;
            sight.bullets.clear();
            let Some(me) = self.state.tanks.iter().find(|tank| tank.id == sight.me) else {
                sight.clear();
                continue;
            };
            sight.reload = me.ready_at.saturating_sub(self.state.tick) as u32;
            sight.map.tiles.clone_from(&self.state.map.tiles);
            let area = Area::around(me.x, me.y, field);
            for tank in &self.state.tanks {
                if area.touches(tank.x, tank.y, TANK_SIZE) {
                    let spot = Spot {
                        x: tank.x,
                        y: tank.y,
                        direction: tank.direction,
                    };
                    sight.place(tank.id, spot);
                } else {
                    sight.forget(tank.id);
                }
            }
            for id in self.state.respawns.keys() {
                sight.forget(*id);
            }
            for bullet in &self.state.bullets {
                if area.touches(bullet.x, bullet.y, BULLET_SIZE) {
                    sight.bullets.push(Spot {
                        x: bullet.x,
                        y: bullet.y,
                        direction: bullet.direction,
                    });
                }
            }
        }
    }

    fn observe(&mut self) {
        self.seen.clear();
        for &seat in &self.outside {
            self.seen.push(observe(&self.seats[seat].sight));
        }
    }

    fn step(&mut self, actions: &[u8]) -> Vec<Report> {
        self.film.clear();
        let mut reports = Vec::with_capacity(self.outside.len());
        let mut facing = Vec::with_capacity(self.outside.len());
        for ((&seat, seen), &action) in self.outside.iter().zip(&self.seen).zip(actions) {
            let seat = &mut self.seats[seat];
            if let Pilot::Outside(wheel) = &mut seat.pilot {
                wheel.chosen = seen.map(|_| Decision::from_action(action));
            }
            facing.push(seat.sight.own().map(|me| me.direction));
            reports.push(Report {
                reward: -potential(&seat.sight) - HURRY,
                alive: seat.sight.own().is_some(),
                steered: seen.is_some(),
                ..Report::default()
            });
        }

        for tick in 0..DECISION_TICKS {
            self.tick(tick >= self.delay, &mut reports);
        }
        self.observe();

        for ((&seat, report), before) in self.outside.iter().zip(&mut reports).zip(facing) {
            let sight = &self.seats[seat].sight;
            let turned = sight.own().is_some_and(|me| Some(me.direction) != before);
            report.reward += DISCOUNT * potential(sight) + f32::from(report.kills)
                - if report.died { self.death } else { 0.0 }
                - if turned { TURN } else { 0.0 };
            if !report.alive {
                report.reward = 0.0;
            }
        }
        reports
    }

    fn tick(&mut self, arrived: bool, reports: &mut [Report]) {
        let mut inputs = Inputs::new();
        for seat in &mut self.seats {
            let decision = seat.pilot.decide(&seat.sight, arrived);
            let input = Input {
                direction: decision.direction,
                fire: decision.fire,
                rewind: 0,
            };
            inputs.insert(seat.sight.me, input);
        }
        let scores = self.state.scores.clone();
        let alive: Vec<bool> = self
            .seats
            .iter()
            .map(|seat| seat.sight.own().is_some())
            .collect();

        step(&mut self.state, &inputs);
        self.age += 1;
        self.look();
        if self.is_filmed {
            self.film.push(Frame::of(&self.state));
        }

        for (index, seat) in self.seats.iter_mut().enumerate() {
            let kills = self.state.scores[&seat.sight.me] - scores[&seat.sight.me];
            let died = alive[index] && seat.sight.own().is_none();
            seat.kills += kills;
            seat.deaths += u32::from(died);
            if let Ok(at) = self.outside.binary_search(&index) {
                reports[at].kills += kills as u8;
                reports[at].died |= died;
            }
        }
    }
}

fn potential(sight: &Sight) -> f32 {
    let Some(me) = sight.own() else {
        return 0.0;
    };
    let distance = sight
        .nearest_enemy(me)
        .map_or(FARTHEST, |enemy| me.distance(enemy).min(FARTHEST));
    -APPROACH * distance as f32 / FARTHEST as f32
}

pub struct Arenas(Vec<Arena>);

impl Arenas {
    pub fn new(plans: Vec<Plan>, seed: u64, death: f32) -> Self {
        let mut seeds = Rng::new(seed);
        let mut first = 0;
        let mut arenas = Vec::with_capacity(plans.len());
        for plan in plans {
            let arena = Arena::new(seeds.next_u64(), plan, death, first);
            first += arena.outside.len();
            arenas.push(arena);
        }
        Self(arenas)
    }

    pub fn outside(&self) -> usize {
        self.0.iter().map(|arena| arena.outside.len()).sum()
    }

    pub fn observations(&self) -> Vec<f32> {
        let mut all = Vec::with_capacity(self.outside() * OBSERVATION);
        for seen in self.0.iter().flat_map(|arena| &arena.seen) {
            all.extend(seen.unwrap_or([0.0; OBSERVATION]));
        }
        all
    }

    pub fn step(&mut self, actions: &[u8]) -> Vec<Report> {
        self.0
            .par_iter_mut()
            .flat_map_iter(|arena| {
                let last = arena.first + arena.outside.len();
                arena.step(&actions[arena.first..last])
            })
            .collect()
    }

    pub fn refresh(&mut self) {
        self.0
            .par_iter_mut()
            .filter(|arena| arena.age >= arena.lifetime)
            .for_each(Arena::restart);
    }

    pub fn start_film(&mut self) {
        for arena in &mut self.0 {
            arena.is_filmed = true;
        }
    }

    pub fn film(&self) -> impl Iterator<Item = &[Frame]> {
        self.0.iter().map(|arena| arena.film.as_slice())
    }

    pub fn totals(&self) -> Vec<[u32; 2]> {
        self.0
            .iter()
            .flat_map(|arena| &arena.seats)
            .map(|seat| [seat.kills, seat.deaths])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crustank_core::{Direction, Map};

    use super::*;

    const LEFT: u8 = 3;
    const RIGHT: u8 = 4;
    const FIRE: u8 = 5;

    fn plan(size: i32, roles: &[Role]) -> Plan {
        Plan {
            size,
            roles: roles.to_vec(),
        }
    }

    fn row(size: i32, roles: &[Role], places: &[i32]) -> Arena {
        let mut arena = Arena::new(1, plan(size, roles), 1.0, 0);
        arena.delay = 0;
        arena.state.map = Map::empty(size);
        for tank in &mut arena.state.tanks {
            tank.x = places[tank.id as usize - 1];
            tank.y = 80;
            tank.direction = Direction::Right;
        }
        arena.look();
        arena.observe();
        arena
    }

    #[test]
    fn kill_pays_the_shooter_and_costs_the_victim() {
        let mut arena = row(32, &[Role::Outside, Role::Outside], &[0, 100]);

        let last = (0..20)
            .map(|_| arena.step(&[FIRE, 0]))
            .find(|reports| reports[0].kills > 0)
            .unwrap();

        assert!(last[0].alive && !last[0].died);
        assert!(last[1].alive && last[1].died);
        assert!(last[0].reward > 0.6, "{last:?}");
        assert!(last[1].reward < -0.7, "{last:?}");
        assert_eq!((arena.seats[0].kills, arena.seats[0].deaths), (1, 0));
        assert_eq!((arena.seats[1].kills, arena.seats[1].deaths), (0, 1));
    }

    #[test]
    fn film_keeps_every_tick_of_the_last_step() {
        let cast = plan(32, &[Role::Outside, Role::Still]);
        let mut arenas = Arenas::new(vec![cast], 1, 1.0);

        arenas.step(&[RIGHT]);
        assert!(arenas.film().all(<[Frame]>::is_empty));

        arenas.start_film();
        arenas.step(&[RIGHT]);
        arenas.step(&[RIGHT]);

        let film = arenas.film().next().unwrap();
        assert_eq!(film.len(), DECISION_TICKS as usize);
        let last = film.last().unwrap();
        assert_eq!(*last, Frame::of(&arenas.0[0].state));
        assert_eq!(last.tiles.len(), 32 * 32);
        assert_eq!(last.tanks.len(), 2);
    }

    #[test]
    fn dead_tank_earns_nothing_until_it_returns() {
        let mut arena = row(32, &[Role::Outside, Role::Outside], &[0, 100]);
        while !arena.step(&[FIRE, 0])[1].died {}

        let after: Vec<Report> = (0..30).map(|_| arena.step(&[0, 0])[1]).collect();

        let dead = after.iter().take_while(|report| !report.alive).count();
        assert!((14..=16).contains(&dead), "{dead}");
        assert!(after[..dead].iter().all(|report| report.reward == 0.0));
        assert!(after[..dead].iter().all(|report| !report.steered));
        assert!(after[dead].alive);
    }

    #[test]
    fn approaching_pays_and_going_back_takes_it_away() {
        let mut arena = row(32, &[Role::Outside, Role::Still], &[0, 200]);

        let mut drive = |action| -> f32 {
            (0..10)
                .map(|_| arena.step(&[action])[0].reward + HURRY)
                .sum()
        };
        let there = drive(RIGHT);
        let back = drive(LEFT);

        assert!(there > 0.08, "{there}");
        assert!((there + back).abs() < 0.06, "{there} {back}");
    }

    #[test]
    fn waiting_is_worse_than_an_even_fight_but_better_than_death() {
        let mut arena = row(32, &[Role::Outside, Role::Still], &[0, 200]);

        let forever = arena.step(&[0])[0].reward / (1.0 - DISCOUNT);

        assert!((-0.7..=-0.2).contains(&forever), "{forever}");
    }

    #[test]
    fn turning_costs_a_little() {
        let reward = |action| {
            let mut arena = row(32, &[Role::Outside, Role::Still], &[40, 200]);
            arena.seats[1].sight.clear();
            let before = potential(&arena.seats[0].sight);
            let reward = arena.step(&[action])[0].reward;
            reward - DISCOUNT * potential(&arena.seats[0].sight) + before
        };

        let difference = reward(RIGHT) - reward(LEFT);

        assert!((difference - TURN).abs() < 1e-5, "{difference}");
    }

    #[test]
    fn only_the_players_view_is_seen() {
        let arena = row(
            128,
            &[Role::Outside, Role::Still, Role::Still],
            &[500, 600, 900],
        );

        let sight = &arena.seats[0].sight;

        assert_eq!(sight.tanks.keys().copied().collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn tank_without_enemies_in_view_is_driven_by_the_scout() {
        let mut arena = row(128, &[Role::Outside, Role::Still], &[200, 900]);

        let reports: Vec<Report> = (0..10).map(|_| arena.step(&[0])[0]).collect();

        let me = arena.seats[0].sight.own().unwrap();
        assert!(reports.iter().all(|one| one.alive && !one.steered));
        assert_ne!((me.x, me.y), (200, 80));
    }

    #[test]
    fn choice_arrives_after_the_delay() {
        let moved = |delay| {
            let mut arena = row(32, &[Role::Outside, Role::Still], &[0, 200]);
            arena.delay = delay;
            arena.step(&[RIGHT]);
            arena.seats[0].sight.own().unwrap().x
        };

        assert_eq!([moved(0), moved(1), moved(2)], [8, 6, 4]);
    }

    #[test]
    fn actions_reach_their_own_arena() {
        let duel = [Role::Outside, Role::Still];
        let crowd = [Role::Still, Role::Outside, Role::Outside];
        let mut arenas = Arenas::new(vec![plan(32, &duel), plan(32, &crowd)], 1, 1.0);
        arenas.0[0] = Arena {
            first: 0,
            ..row(32, &duel, &[0, 200])
        };
        arenas.0[1] = Arena {
            first: 1,
            ..row(32, &crowd, &[0, 60, 120])
        };

        arenas.step(&[RIGHT, 0, RIGHT]);

        let x = |arena: usize, seat: usize| arenas.0[arena].seats[seat].sight.own().unwrap().x;
        assert_eq!([x(0, 0), x(1, 1), x(1, 2)], [8, 60, 128]);
        assert_eq!(arenas.outside(), 3);
        assert_eq!(arenas.observations().len(), 3 * OBSERVATION);
    }

    #[test]
    fn refresh_renews_only_the_old_worlds_and_keeps_the_totals() {
        let roles = [Role::Hunter, Role::Wanderer, Role::Hunter];
        let mut arenas = Arenas::new(vec![plan(32, &roles), plan(32, &roles)], 4, 1.0);
        for _ in 0..200 {
            arenas.step(&[]);
        }
        arenas.0[0].lifetime = 1;
        arenas.0[1].lifetime = 1 << 30;
        let totals = arenas.totals();

        arenas.refresh();

        assert!(totals.iter().any(|one| one[0] > 0));
        assert_eq!(arenas.totals(), totals);
        assert_eq!([arenas.0[0].age, arenas.0[1].age], [0, 800]);
    }

    #[test]
    fn same_seed_repeats_the_same_fight() {
        let play = || {
            let roles = [Role::Outside, Role::Hunter, Role::Wanderer, Role::Hunter];
            let mut arenas = Arenas::new((0..6).map(|_| plan(48, &roles)).collect(), 9, 1.0);
            let mut reports = Vec::new();
            for turn in 0..300u32 {
                let actions: Vec<u8> = (0..6).map(|seat| ((turn + seat) % 10) as u8).collect();
                reports.extend(arenas.step(&actions));
                arenas.refresh();
            }
            (reports, arenas.totals())
        };

        assert_eq!(play(), play());
    }

    #[test]
    fn any_seat_may_be_the_first_to_appear() {
        let mut firsts = std::collections::BTreeMap::new();
        for seed in 0..300 {
            let arena = Arena::new(seed, plan(32, &[Role::Still; 3]), 1.0, 0);
            *firsts.entry(arena.state.tanks[0].id).or_insert(0) += 1;
        }

        assert!(firsts.values().all(|count| (70..=130).contains(count)));
        assert_eq!(firsts.len(), 3);
    }
}
