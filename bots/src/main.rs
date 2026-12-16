mod delay;
mod feed;
mod link;
mod net;
mod times;

use std::{
    collections::VecDeque,
    env,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use crustank_core::TICK_RATE;
use crustank_pilot::{Decision, hunter::Hunter, sight::Sight, wanderer::Wanderer};
use crustank_protocol::{Input, ServerMessage, server_message::Kind};
use tokio::time::{interval, sleep};

use crate::{
    delay::Delayed,
    feed::{Feed, wire_direction},
    link::Network,
    net::{Net, NetPilot},
    times::Times,
};

const DEFAULT_BOTS: u64 = 100;
const DEFAULT_URL: &str = "ws://127.0.0.1:3000/ws";
const CONNECT_EVERY: Duration = Duration::from_millis(5);
const REPORT_SECONDS: u64 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Load,
    Wander,
    Hunt,
    Net,
    Mix,
}

enum Pilot {
    Wanderer(Wanderer),
    Hunter(Box<Hunter>),
    Net(Box<NetPilot>),
}

impl Pilot {
    fn new(mode: Mode, index: u64, net: Option<&Net>) -> Self {
        let seed = index + 1;
        let second_of_pair = index.div_ceil(2) % 2 == 1;
        match (mode, net) {
            (Mode::Net, Some(net)) => Self::Net(Box::new(NetPilot::new(net.clone(), seed))),
            (Mode::Mix, Some(net)) if !second_of_pair => {
                Self::Net(Box::new(NetPilot::new(net.clone(), seed)))
            }
            (Mode::Hunt | Mode::Mix, _) => Self::Hunter(Box::new(Hunter::new(seed))),
            _ => Self::Wanderer(Wanderer::new(seed)),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Wanderer(_) => "random",
            Self::Hunter(_) => "hunter",
            Self::Net(_) => "neural",
        }
    }

    fn decide(&mut self, sight: &Sight) -> Decision {
        match self {
            Self::Wanderer(wanderer) => wanderer.decide(),
            Self::Hunter(hunter) => hunter.decide(sight),
            Self::Net(pilot) => pilot.decide(sight),
        }
    }
}

#[derive(Default)]
struct Stats {
    connected: AtomicU64,
    failed: AtomicU64,
    received_bytes: AtomicU64,
    received_messages: AtomicU64,
    sent_messages: AtomicU64,
    kills: AtomicU64,
    deaths: AtomicU64,
    pauses: Times,
    answers: Times,
}

#[tokio::main]
async fn main() {
    let mut count = DEFAULT_BOTS;
    let mut url = DEFAULT_URL.to_string();
    let mut mode = Mode::Load;
    let mut net_path = None;
    for argument in env::args().skip(1) {
        match argument.as_str() {
            "load" => mode = Mode::Load,
            "wander" => mode = Mode::Wander,
            "hunt" => mode = Mode::Hunt,
            "net" => mode = Mode::Net,
            "mix" => mode = Mode::Mix,
            path if path.ends_with(".onnx") => {
                if mode != Mode::Mix {
                    mode = Mode::Net;
                }
                net_path = Some(argument);
            }
            other => match other.parse() {
                Ok(number) => count = number,
                Err(_) => url = argument,
            },
        }
    }
    let delay_step = env::var("DELAY_STEP").map_or(0, |step| {
        step.parse()
            .expect("DELAY_STEP is a number of milliseconds")
    });
    let net = matches!(mode, Mode::Net | Mode::Mix).then(|| match net_path {
        Some(path) => Net::load(path).expect("net file is readable"),
        None => Net::champion().expect("the built-in net is fine"),
    });
    let stats = Arc::new(Stats::default());

    println!("starting {count} bots in {mode:?} mode against {url}");
    let network = Arc::new(Network::new(url).await.expect("server is reachable"));
    tokio::spawn(report(mode, Arc::clone(&stats)));
    for index in 0..count {
        let pilot = Pilot::new(mode, index, net.as_ref());
        let delay = Duration::from_millis(index * delay_step);
        let watching = mode != Mode::Load;
        let network = Arc::clone(&network);
        tokio::spawn(bot(
            pilot,
            delay,
            watching,
            network,
            index as usize,
            Arc::clone(&stats),
        ));
        sleep(CONNECT_EVERY).await;
    }

    tokio::signal::ctrl_c().await.unwrap();
}

async fn bot(
    mut pilot: Pilot,
    delay: Duration,
    watching: bool,
    network: Arc<Network>,
    number: usize,
    stats: Arc<Stats>,
) {
    let introduction = format!("bot={}&delay={}", pilot.name(), delay.as_millis());
    let mut link = match network.connect(number, &introduction).await {
        Ok(link) => link,
        Err(error) => {
            if stats.failed.fetch_add(1, Ordering::Relaxed) == 0 {
                eprintln!("cannot connect: {error}");
            }
            return;
        }
    };
    stats.connected.fetch_add(1, Ordering::Relaxed);

    let mut arriving = Delayed::new(delay / 2);
    let mut leaving = Delayed::new(delay / 2);
    let mut feed = Feed::new();
    let mut sequence = 0;
    let mut updated: Option<(u32, Instant)> = None;
    let mut unanswered: VecDeque<(u32, Instant)> = VecDeque::new();
    let mut ticker = interval(Duration::from_micros(1_000_000 / TICK_RATE));

    loop {
        tokio::select! {
            received = link.receive() => {
                let Some(received) = received else {
                    break;
                };
                arriving.push(received);
            }
            (message, size) = arriving.next() => {
                stats.received_bytes.fetch_add(size as u64, Ordering::Relaxed);
                stats.received_messages.fetch_add(1, Ordering::Relaxed);
                if let Some(tick) = tick_of(&message)
                    && updated.is_none_or(|(before, _)| tick > before)
                {
                    let now = Instant::now();
                    if let Some((_, before)) = updated.replace((tick, now)) {
                        stats.pauses.record(now - before);
                    }
                }
                let ack = ack_of(&message);
                while let Some(&(sequence, sent)) = unanswered.front()
                    && sequence <= ack
                {
                    unanswered.pop_front();
                    if sequence == ack {
                        stats.answers.record(sent.elapsed());
                    }
                }
                if watching {
                    let before = feed.score;
                    let alive = feed.sight.own().is_some();
                    feed.apply(message);
                    let gained = feed.score.saturating_sub(before);
                    stats.kills.fetch_add(u64::from(gained), Ordering::Relaxed);
                    if alive && feed.sight.own().is_none() {
                        stats.deaths.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            _ = ticker.tick() => {
                let decision = pilot.decide(&feed.sight);
                feed.sent(decision.fire);
                sequence += 1;
                let input = Input {
                    direction: decision.direction.map(|direction| wire_direction(direction) as i32),
                    fire: decision.fire,
                    sequence,
                    seen_tick: if decision.fire { feed.sight.tick } else { 0 },
                };
                unanswered.push_back((sequence, Instant::now()));
                leaving.push(input);
            }
            input = leaving.next() => {
                if !link.send(input).await {
                    break;
                }
                stats.sent_messages.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    stats.connected.fetch_sub(1, Ordering::Relaxed);
}

fn ack_of(message: &ServerMessage) -> u32 {
    match &message.kind {
        Some(Kind::Delta(delta)) => delta.ack,
        Some(Kind::Snapshot(snapshot)) => snapshot.ack,
        _ => 0,
    }
}

fn tick_of(message: &ServerMessage) -> Option<u32> {
    match &message.kind {
        Some(Kind::Delta(delta)) => Some(delta.tick),
        Some(Kind::Snapshot(snapshot)) => Some(snapshot.tick),
        _ => None,
    }
}

async fn report(mode: Mode, stats: Arc<Stats>) {
    let mut ticker = interval(Duration::from_secs(REPORT_SECONDS));
    ticker.tick().await;

    loop {
        ticker.tick().await;
        let connected = stats.connected.load(Ordering::Relaxed);
        let failed = stats.failed.load(Ordering::Relaxed);
        let bytes = stats.received_bytes.swap(0, Ordering::Relaxed);
        let received = stats.received_messages.swap(0, Ordering::Relaxed);
        let sent = stats.sent_messages.swap(0, Ordering::Relaxed);
        let kills = stats.kills.load(Ordering::Relaxed);
        let deaths = stats.deaths.load(Ordering::Relaxed);
        if let (Some(bytes), Some(received), Some(sent)) = (
            bytes.checked_div(connected),
            received.checked_div(connected),
            sent.checked_div(connected),
        ) {
            let kills = if mode == Mode::Load {
                String::new()
            } else {
                format!(", {kills} kills and {deaths} deaths in total")
            };
            println!(
                "bots: {connected} connected, {failed} failed, per bot: {} B/s in, {} msg/s in, {} msg/s out{kills}",
                bytes / REPORT_SECONDS,
                received / REPORT_SECONDS,
                sent / REPORT_SECONDS,
            );
        } else {
            println!("bots: 0 connected, {failed} failed");
        }
        if let Some(summary) = stats.pauses.take() {
            println!("bots: pause between updates: {summary}");
        }
        if let Some(summary) = stats.answers.take() {
            println!("bots: answer to a command: {summary}");
        }
    }
}
