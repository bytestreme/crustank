use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use crustank_core::{Input, Inputs, MAX_REWIND, Map, TICK_RATE, Tile};
use crustank_protocol::Pilot;

use crate::{
    rules::Rules,
    view::{Ranking, World, changed_chunks, chunks_per_side},
    wire::About,
};

pub const TICK: Duration = Duration::from_micros(1_000_000 / TICK_RATE);

const QUEUE_LIMIT: usize = 4;
const SURPLUS_TICKS: u64 = TICK_RATE;
const REPORT_TICKS: usize = 5 * TICK_RATE as usize;
const RANKING_TICKS: u64 = TICK_RATE;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Profile {
    pub pilot: Pilot,
    pub ping_ms: u32,
}

pub enum Event {
    Join(u32, Profile),
    Ping(u32, u32),
    Leave(u32),
    Input(u32, Command),
}

pub struct Command {
    pub sequence: u32,
    pub seen_tick: u32,
    pub input: Input,
}

struct Publisher {
    tiles: Arc<Vec<Tile>>,
    chunk_versions: Arc<Vec<u32>>,
    ranking: Arc<Ranking>,
}

impl Publisher {
    fn new(rules: &impl Rules) -> Self {
        let map = rules.map();
        let per_side = chunks_per_side(map.size);
        Self {
            tiles: Arc::new(map.tiles.clone()),
            chunk_versions: Arc::new(vec![1; (per_side * per_side) as usize]),
            ranking: Arc::new(Ranking::new(0, rules.scores(), &BTreeMap::new())),
        }
    }

    fn publish(
        &mut self,
        rules: &impl Rules,
        acks: &BTreeMap<u32, u32>,
        profiles: &BTreeMap<u32, Profile>,
    ) -> World {
        let (tick, map, scores) = (rules.tick(), rules.map(), rules.scores());
        if *self.tiles != map.tiles {
            let mut versions = self.chunk_versions.to_vec();
            for chunk in changed_chunks(&self.tiles, &map.tiles, map.size) {
                versions[chunk] += 1;
            }
            self.chunk_versions = Arc::new(versions);
            self.tiles = Arc::new(map.tiles.clone());
        }
        if tick.is_multiple_of(RANKING_TICKS) || self.ranking.places.len() != scores.len() {
            self.ranking = Arc::new(Ranking::new(tick, scores, profiles));
        }

        World {
            tick,
            size: map.size,
            scene: rules.scene(),
            tiles: Arc::clone(&self.tiles),
            chunk_versions: Arc::clone(&self.chunk_versions),
            acks: acks.clone(),
            ranking: Arc::clone(&self.ranking),
            tick_time: Duration::ZERO,
        }
    }
}

#[derive(Default)]
struct Commands {
    queues: BTreeMap<u32, Queue>,
    inputs: Inputs,
    acks: BTreeMap<u32, u32>,
}

#[derive(Default)]
struct Queue {
    received: u32,
    waiting: VecDeque<Command>,
    surplus: Option<usize>,
}

impl Queue {
    fn push(&mut self, command: Command) {
        if command.sequence <= self.received {
            return;
        }
        self.received = command.sequence;
        if self.waiting.len() == QUEUE_LIMIT {
            self.skip();
        }
        self.waiting.push_back(command);
    }

    fn take(&mut self, tick: u64) -> Option<Command> {
        let command = self.waiting.pop_front();
        let left = self.waiting.len();
        let surplus = self.surplus.map_or(left, |surplus| surplus.min(left));
        self.surplus = Some(surplus);
        if tick.is_multiple_of(SURPLUS_TICKS) {
            for _ in 0..surplus {
                self.skip();
            }
            self.surplus = None;
        }
        command
    }

    fn skip(&mut self) {
        if let Some(skipped) = self.waiting.pop_front()
            && let Some(next) = self.waiting.front_mut()
        {
            next.input.fire |= skipped.input.fire;
        }
    }
}

impl Commands {
    fn push(&mut self, id: u32, command: Command) {
        self.queues.entry(id).or_default().push(command);
    }

    fn advance(&mut self, tick: u64) {
        for (&id, queue) in &mut self.queues {
            if let Some(command) = queue.take(tick) {
                let mut input = command.input;
                input.rewind = rewind(tick, command.seen_tick);
                self.inputs.insert(id, input);
                self.acks.insert(id, command.sequence);
            }
        }
    }

    fn forget(&mut self, id: u32) {
        self.queues.remove(&id);
        self.inputs.remove(&id);
        self.acks.remove(&id);
    }
}

#[derive(Default)]
struct TickTimes {
    samples: Vec<Duration>,
}

struct Summary {
    median: Duration,
    p99: Duration,
    max: Duration,
    late: usize,
}

impl TickTimes {
    fn record(&mut self, elapsed: Duration) {
        self.samples.push(elapsed);
    }

    fn is_full(&self) -> bool {
        self.samples.len() >= REPORT_TICKS
    }

    fn summarize(&mut self, budget: Duration) -> Summary {
        self.samples.sort();
        let summary = Summary {
            median: percentile(&self.samples, 50),
            p99: percentile(&self.samples, 99),
            max: percentile(&self.samples, 100),
            late: self.samples.iter().filter(|&&time| time > budget).count(),
        };
        self.samples.clear();
        summary
    }
}

fn percentile(sorted: &[Duration], percent: usize) -> Duration {
    if sorted.is_empty() {
        return Duration::ZERO;
    }
    let rank = (sorted.len() * percent).div_ceil(100).max(1);
    sorted[rank - 1]
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

fn rewind(tick: u64, seen_tick: u32) -> u32 {
    if seen_tick == 0 {
        return 0;
    }
    let ticks_ago = tick.saturating_sub(u64::from(seen_tick));
    ticks_ago.min(MAX_REWIND as u64) as u32
}

pub struct Game<R> {
    rules: R,
    fresh_map: Map,
    publisher: Publisher,
    commands: Commands,
    profiles: BTreeMap<u32, Profile>,
    times: TickTimes,
    usual_time: Duration,
}

impl<R: Rules> Game<R> {
    pub fn new(rules: R) -> Self {
        Self {
            publisher: Publisher::new(&rules),
            commands: Commands::default(),
            profiles: BTreeMap::new(),
            times: TickTimes::default(),
            usual_time: Duration::ZERO,
            fresh_map: rules.map().clone(),
            rules,
        }
    }

    pub fn name(&self) -> &'static str {
        R::NAME
    }

    pub fn about(&self) -> About {
        About {
            game: R::GAME,
            field_tiles: self.rules.map().size as u32,
        }
    }

    pub fn apply(&mut self, event: Event) {
        match event {
            Event::Join(id, profile) => {
                if profile.pilot == Pilot::Human && !self.has_people() {
                    self.rules.restart(self.fresh_map.clone());
                }
                self.profiles.insert(id, profile);
                self.rules.join(id);
            }
            Event::Ping(id, ping_ms) => {
                if let Some(profile) = self.profiles.get_mut(&id)
                    && profile.pilot == Pilot::Human
                {
                    profile.ping_ms = ping_ms;
                }
            }
            Event::Leave(id) => {
                self.profiles.remove(&id);
                self.rules.leave(id);
                self.commands.forget(id);
            }
            Event::Input(id, command) => self.commands.push(id, command),
        }
    }

    fn has_people(&self) -> bool {
        self.profiles
            .values()
            .any(|profile| profile.pilot == Pilot::Human)
    }

    pub fn tick(&mut self) -> Arc<World> {
        let started = Instant::now();

        self.commands.advance(self.rules.tick());
        self.rules.step(&self.commands.inputs);
        let mut world = self
            .publisher
            .publish(&self.rules, &self.commands.acks, &self.profiles);
        world.tick_time = self.usual_time;

        let elapsed = started.elapsed();
        self.usual_time = (self.usual_time * 9 + elapsed) / 10;
        self.times.record(elapsed);
        if self.times.is_full() {
            self.report();
        }
        Arc::new(world)
    }

    fn report(&mut self) {
        let summary = self.times.summarize(TICK);
        println!(
            "tick: {}, {} players, median {:.3} ms, p99 {:.3} ms, max {:.3} ms of {:.1} ms, late {}",
            R::NAME,
            self.rules.scores().len(),
            millis(summary.median),
            millis(summary.p99),
            millis(summary.max),
            millis(TICK),
            summary.late,
        );
    }
}

#[cfg(test)]
mod tests {
    use crustank_core::Direction;
    use crustank_tanks::State;

    use super::*;

    fn command(sequence: u32, direction: Direction) -> Command {
        Command {
            sequence,
            seen_tick: 0,
            input: Input {
                direction: Some(direction),
                fire: false,
                rewind: 0,
            },
        }
    }

    #[test]
    fn one_command_is_taken_per_tick() {
        let mut commands = Commands::default();
        commands.push(1, command(1, Direction::Up));
        commands.push(1, command(2, Direction::Down));

        commands.advance(0);

        assert_eq!(commands.acks[&1], 1);
        assert_eq!(commands.inputs[&1].direction, Some(Direction::Up));
    }

    #[test]
    fn last_input_stays_when_queue_is_empty() {
        let mut commands = Commands::default();
        commands.push(1, command(1, Direction::Left));
        commands.advance(0);

        commands.advance(0);

        assert_eq!(commands.acks[&1], 1);
        assert_eq!(commands.inputs[&1].direction, Some(Direction::Left));
    }

    #[test]
    fn flood_of_commands_does_not_speed_up_the_player() {
        let mut commands = Commands::default();
        for sequence in 1..=1000 {
            commands.push(1, command(sequence, Direction::Right));
        }

        let mut ticks = 0;
        while !commands.queues[&1].waiting.is_empty() {
            commands.advance(1);
            ticks += 1;
        }

        assert_eq!(ticks, QUEUE_LIMIT);
        assert_eq!(commands.acks[&1], 1000);
    }

    fn shot_seen_at(seen_tick: u32) -> Command {
        Command {
            sequence: 1,
            seen_tick,
            input: Input {
                direction: None,
                fire: true,
                rewind: 0,
            },
        }
    }

    #[test]
    fn rewind_is_how_long_ago_the_shooter_saw_the_world() {
        let mut commands = Commands::default();
        commands.push(1, shot_seen_at(100));

        commands.advance(105);

        assert_eq!(commands.inputs[&1].rewind, 5);
    }

    #[test]
    fn rewind_is_capped() {
        let mut commands = Commands::default();
        commands.push(1, shot_seen_at(100));

        commands.advance(100_000);

        assert_eq!(commands.inputs[&1].rewind, MAX_REWIND as u32);
    }

    #[test]
    fn seen_tick_from_the_future_gives_no_rewind() {
        let mut commands = Commands::default();
        commands.push(1, shot_seen_at(500));

        commands.advance(100);

        assert_eq!(commands.inputs[&1].rewind, 0);
    }

    #[test]
    fn missing_seen_tick_gives_no_rewind() {
        let mut commands = Commands::default();
        commands.push(1, shot_seen_at(0));

        commands.advance(100);

        assert_eq!(commands.inputs[&1].rewind, 0);
    }

    #[test]
    fn publisher_bumps_only_the_touched_chunk() {
        let mut state = State::with_map(crustank_core::Map::empty(64), vec![(0, 0)]);
        state.map.tiles[0] = Tile::Brick;
        let mut publisher = Publisher::new(&state);
        let acks = BTreeMap::new();

        let before = publisher.publish(&state, &acks, &BTreeMap::new());
        state.map.tiles[0] = Tile::Empty;
        let after = publisher.publish(&state, &acks, &BTreeMap::new());

        assert_eq!(after.chunk_versions[0], before.chunk_versions[0] + 1);
        assert_eq!(after.chunk_versions[1..], before.chunk_versions[1..]);
        assert_eq!(after.tiles[0], Tile::Empty);
    }

    #[test]
    fn publisher_shares_the_map_while_it_does_not_change() {
        let state = State::with_map(crustank_core::Map::empty(64), vec![(0, 0)]);
        let mut publisher = Publisher::new(&state);
        let acks = BTreeMap::new();

        let first = publisher.publish(&state, &acks, &BTreeMap::new());
        let second = publisher.publish(&state, &acks, &BTreeMap::new());

        assert!(Arc::ptr_eq(&first.tiles, &second.tiles));
        assert!(Arc::ptr_eq(&first.chunk_versions, &second.chunk_versions));
    }

    #[test]
    fn publisher_refreshes_ranking_when_a_player_joins() {
        let mut state = State::with_map(crustank_core::Map::empty(64), vec![(0, 0)]);
        state.tick = 1;
        let mut publisher = Publisher::new(&state);
        state.add_tank(5);

        let world = publisher.publish(&state, &BTreeMap::new(), &BTreeMap::new());

        assert_eq!(world.ranking.places[&5].place, 1);
    }

    #[test]
    fn people_tell_their_ping_and_bots_keep_the_one_they_came_with() {
        let mut game = Game::new(State::with_map(
            crustank_core::Map::empty(64),
            vec![(0, 0), (64, 64)],
        ));
        let bot = Profile {
            pilot: Pilot::Neural,
            ping_ms: 30,
        };
        game.apply(Event::Join(1, Profile::default()));
        game.apply(Event::Join(2, bot));

        game.apply(Event::Ping(1, 110));
        game.apply(Event::Ping(2, 1));
        let world = game.tick();

        let (person, bot) = (world.ranking.places[&1], world.ranking.places[&2]);
        assert_eq!((person.pilot(), person.ping_ms), (Pilot::Human, 110));
        assert_eq!((bot.pilot(), bot.ping_ms), (Pilot::Neural, 30));
    }

    const BOT: Profile = Profile {
        pilot: Pilot::Hunter,
        ping_ms: 0,
    };

    fn game_of_bots() -> Game<State> {
        let mut map = crustank_core::Map::empty(64);
        map.tiles[70] = Tile::Brick;
        let mut game = Game::new(State::with_map(map, vec![(0, 0), (64, 64), (128, 128)]));
        game.apply(Event::Join(1, BOT));
        game.apply(Event::Join(2, BOT));
        for _ in 0..20 {
            game.tick();
        }
        game.rules.scores.insert(1, 50);
        game.rules.map.tiles[70] = Tile::Empty;
        game.tick();
        game
    }

    fn is_untouched(game: &Game<State>) -> bool {
        game.rules.scores[&1] == 50 && game.rules.map.tiles[70] == Tile::Empty
    }

    #[test]
    fn first_person_starts_the_game_over() {
        let mut game = game_of_bots();
        let before = game.tick();
        game.rules.tanks.retain(|tank| tank.id != 2);
        game.rules.respawns.insert(2, game.rules.tick + 60);

        game.apply(Event::Join(3, Profile::default()));
        let after = game.tick();

        assert!(after.tick > before.tick);
        assert_eq!(after.tiles[70], Tile::Brick);
        assert!(after.chunk_versions[0] > before.chunk_versions[0]);
        assert_eq!(game.rules.tanks.len(), 3);
        assert!(after.ranking.places.values().all(|place| place.score == 0));
        assert_eq!(game.rules.history.len(), 1);
    }

    #[test]
    fn game_goes_on_when_more_people_or_bots_join() {
        let mut game = game_of_bots();
        game.apply(Event::Join(3, BOT));
        assert!(is_untouched(&game));

        let mut game = game_of_bots();
        game.apply(Event::Join(3, Profile::default()));
        game.rules.scores.insert(1, 50);
        game.rules.map.tiles[70] = Tile::Empty;
        game.apply(Event::Join(4, Profile::default()));
        assert!(is_untouched(&game));
    }

    #[test]
    fn game_starts_over_again_after_all_the_people_left() {
        let mut game = game_of_bots();
        game.apply(Event::Join(3, Profile::default()));
        game.rules.scores.insert(1, 50);
        game.apply(Event::Leave(3));
        assert_eq!(game.rules.scores[&1], 50);

        game.apply(Event::Join(4, Profile::default()));

        assert_eq!(game.rules.scores[&1], 0);
    }

    #[test]
    fn player_appears_moves_and_leaves() {
        let mut game = Game::new(State::with_map(crustank_core::Map::empty(64), vec![(0, 0)]));

        game.apply(Event::Join(1, Profile::default()));
        game.tick();
        let start = game.rules.tanks[0].x;
        game.apply(Event::Input(1, command(7, Direction::Right)));
        let after = game.tick();

        assert!(game.rules.tanks[0].x > start);
        assert_eq!(after.acks[&1], 7);

        game.apply(Event::Leave(1));
        game.tick();
        assert!(game.rules.tanks.is_empty());
    }

    fn times(millis: impl IntoIterator<Item = u64>) -> TickTimes {
        let mut times = TickTimes::default();
        for value in millis {
            times.record(Duration::from_millis(value));
        }
        times
    }

    #[test]
    fn summary_picks_median_p99_and_max() {
        let mut times = times((1..=100).rev());

        let summary = times.summarize(Duration::from_millis(33));

        assert_eq!(summary.median, Duration::from_millis(50));
        assert_eq!(summary.p99, Duration::from_millis(99));
        assert_eq!(summary.max, Duration::from_millis(100));
    }

    #[test]
    fn summary_counts_ticks_over_budget() {
        let mut times = times([1, 2, 40, 3, 50]);

        let summary = times.summarize(Duration::from_millis(33));

        assert_eq!(summary.late, 2);
    }

    #[test]
    fn summary_starts_a_new_window() {
        let mut times = times([5, 6, 7]);

        times.summarize(Duration::from_millis(33));

        assert!(times.samples.is_empty());
    }

    #[test]
    fn single_sample_is_every_percentile() {
        let mut times = times([7]);

        let summary = times.summarize(Duration::from_millis(33));

        assert_eq!(summary.median, Duration::from_millis(7));
        assert_eq!(summary.p99, Duration::from_millis(7));
        assert_eq!(summary.max, Duration::from_millis(7));
    }

    #[test]
    fn repeated_command_is_taken_once() {
        let mut commands = Commands::default();
        commands.push(1, command(1, Direction::Up));
        commands.push(1, command(2, Direction::Down));
        commands.push(1, command(1, Direction::Up));
        commands.push(1, command(2, Direction::Down));
        commands.push(1, command(3, Direction::Left));

        assert_eq!(commands.queues[&1].waiting.len(), 3);
    }

    fn steady_stream(commands: &mut Commands, sequences: std::ops::Range<u32>, first_tick: u64) {
        for (sequence, tick) in sequences.zip(first_tick..) {
            commands.push(1, command(sequence, Direction::Right));
            commands.advance(tick);
        }
    }

    #[test]
    fn surplus_after_a_hiccup_is_gone_in_two_seconds() {
        let mut commands = Commands::default();
        for sequence in 1..=3 {
            commands.push(1, command(sequence, Direction::Right));
        }

        steady_stream(&mut commands, 4..4 + 2 * SURPLUS_TICKS as u32, 1);

        assert!(commands.queues[&1].waiting.is_empty());
        assert_eq!(commands.acks[&1], 3 + 2 * SURPLUS_TICKS as u32);
    }

    #[test]
    fn steady_stream_loses_nothing() {
        let mut commands = Commands::default();

        for sequence in 1..=4 * SURPLUS_TICKS as u32 {
            commands.push(1, command(sequence, Direction::Right));
            commands.advance(u64::from(sequence));
            assert_eq!(commands.acks[&1], sequence);
        }
    }

    #[test]
    fn shot_among_skipped_commands_is_fired_later() {
        let mut queue = Queue::default();
        queue.push(command(1, Direction::Up));
        queue.push(Command {
            sequence: 2,
            ..shot_seen_at(0)
        });
        queue.push(command(3, Direction::Up));

        queue.take(1);
        queue.skip();

        assert!(queue.take(2).unwrap().input.fire);
    }

    #[test]
    fn players_do_not_share_queues() {
        let mut commands = Commands::default();
        commands.push(1, command(5, Direction::Up));
        commands.push(2, command(9, Direction::Down));

        commands.advance(0);

        assert_eq!(commands.acks[&1], 5);
        assert_eq!(commands.acks[&2], 9);
    }

    #[test]
    fn player_who_left_is_forgotten() {
        let mut commands = Commands::default();
        commands.push(1, command(1, Direction::Up));
        commands.advance(0);

        commands.forget(1);

        assert!(commands.inputs.is_empty());
        assert!(commands.acks.is_empty());
        assert!(commands.queues.is_empty());
    }
}
