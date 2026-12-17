use std::{
    collections::{BTreeMap, VecDeque},
    env,
    time::{Duration, Instant},
};

use crustank_bombers::{State, step};
use crustank_core::{Input, Inputs, TICK_RATE};
use crustank_pilot::{Decision, sapper::Sapper, yard::Yard};

struct Player {
    pilot: Sapper,
    delay: usize,
    seen: VecDeque<Yard>,
    unconfirmed: VecDeque<Decision>,
    deaths: u32,
    lived: u64,
}

fn main() {
    let setting = |name: &str, default: u64| {
        env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    let (count, size) = (setting("BOTS", 40) as u32, setting("WORLD", 160) as i32);
    let (minutes, delay_ms) = (setting("MINUTES", 5), setting("DELAY_STEP", 10));

    let mut state = State::generated(setting("SEED", 1), size);
    let mut players: BTreeMap<u32, Player> = BTreeMap::new();
    for id in 1..=count {
        state.add_bomber(id);
        let delay = (u64::from(id - 1) * delay_ms * TICK_RATE / 1000) as usize;
        players.insert(
            id,
            Player {
                pilot: Sapper::new(u64::from(id)),
                delay,
                seen: VecDeque::new(),
                unconfirmed: VecDeque::from(vec![Decision::default(); delay]),
                deaths: 0,
                lived: 0,
            },
        );
    }

    let (mut thinking, mut longest) = (Duration::ZERO, Duration::ZERO);
    let (mut bricks, mut best) = (0, 0);
    let ticks = minutes * 60 * TICK_RATE;
    for _ in 0..ticks {
        let mut inputs = Inputs::new();
        for (&id, player) in &mut players {
            player.seen.push_back(Yard::of(&state, id));
            let late = player.delay / 2;
            if player.seen.len() <= late {
                continue;
            }
            let yard = player.seen.pop_front().expect("it was pushed");
            let started = Instant::now();
            let decision = player
                .pilot
                .decide(&yard, player.unconfirmed.iter().copied());
            let spent = started.elapsed();
            thinking += spent;
            longest = longest.max(spent);
            player.unconfirmed.push_back(decision);
            let Decision { direction, fire } = player.unconfirmed[late];
            player.unconfirmed.pop_front();
            let rewind = 0;
            inputs.insert(
                id,
                Input {
                    direction,
                    fire,
                    rewind,
                },
            );
        }
        let alive: Vec<u32> = state.bombers.iter().map(|bomber| bomber.id).collect();
        let before = state.regrowth.len();
        step(&mut state, &inputs);
        bricks += state.regrowth.len().saturating_sub(before);
        for id in alive {
            let player = players.get_mut(&id).expect("everyone is known");
            player.lived += 1;
            player.deaths += u32::from(state.respawns.contains_key(&id));
        }
        let kits = state.bombers.iter().map(|one| one.kit);
        best = best.max(
            kits.map(|kit| kit.bombs as i32 + kit.range)
                .max()
                .unwrap_or(0),
        );
    }

    let deaths: u32 = players.values().map(|player| player.deaths).sum();
    let kills: u32 = state.scores.values().sum();
    let lived: u64 = players.values().map(|player| player.lived).sum();
    println!(
        "{count} bots, {minutes} min: {kills} kills, {} deaths of one's own bomb, a life lasts {:.0} s, {bricks} bricks, bombs and range up to {best}",
        deaths - kills.min(deaths),
        lived as f64 / TICK_RATE as f64 / f64::from(deaths.max(1)),
    );
    println!(
        "a decision takes {:.0} us on average, {:.0} us at most",
        thinking.as_secs_f64() * 1e6 / (ticks * u64::from(count)) as f64,
        longest.as_secs_f64() * 1e6,
    );
    for group in players.values().collect::<Vec<_>>().chunks(10) {
        let delay = group[0].delay;
        let deaths: u32 = group.iter().map(|player| player.deaths).sum();
        println!("delay from {delay} ticks: {deaths} deaths");
    }
}
