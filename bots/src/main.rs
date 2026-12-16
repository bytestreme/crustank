mod feed;
mod net;
mod pauses;

use std::{
    env,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use crustank_core::TICK_RATE;
use crustank_pilot::{Decision, hunter::Hunter, sight::Sight, wanderer::Wanderer};
use crustank_protocol::{
    ClientMessage, Input, ServerMessage, client_message::Kind, server_message,
};
use futures_util::{SinkExt, StreamExt};
use prost::Message as _;
use tokio::time::{interval, sleep};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

use crate::{
    feed::{Feed, wire_direction},
    net::{Net, NetPilot},
    pauses::Pauses,
};

const DEFAULT_BOTS: u64 = 100;
const DEFAULT_URL: &str = "ws://127.0.0.1:3000/ws";
const DEFAULT_NET: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/nets/champion.onnx");
const CONNECTS_PER_SECOND: u64 = 200;
const REPORT_SECONDS: u64 = 5;
const READ_BUFFER: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Load,
    Wander,
    Hunt,
    Net,
}

enum Pilot {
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

#[derive(Default)]
struct Stats {
    connected: AtomicU64,
    failed: AtomicU64,
    received_bytes: AtomicU64,
    received_messages: AtomicU64,
    sent_messages: AtomicU64,
    kills: AtomicU64,
    deaths: AtomicU64,
    pauses: Pauses,
}

#[tokio::main]
async fn main() {
    let mut count = DEFAULT_BOTS;
    let mut url = DEFAULT_URL.to_string();
    let mut mode = Mode::Load;
    let mut net_path = DEFAULT_NET.to_string();
    for argument in env::args().skip(1) {
        match argument.as_str() {
            "load" => mode = Mode::Load,
            "wander" => mode = Mode::Wander,
            "hunt" => mode = Mode::Hunt,
            "net" => mode = Mode::Net,
            path if path.ends_with(".onnx") => {
                mode = Mode::Net;
                net_path = argument;
            }
            other => match other.parse() {
                Ok(number) => count = number,
                Err(_) => url = argument,
            },
        }
    }
    let net = (mode == Mode::Net).then(|| Net::load(&net_path).expect("net file is readable"));
    let stats = Arc::new(Stats::default());

    println!("starting {count} bots in {mode:?} mode against {url}");
    tokio::spawn(report(mode, Arc::clone(&stats)));
    for index in 0..count {
        let seed = index + 1;
        let pilot = match (&net, mode) {
            (Some(net), _) => Pilot::Net(Box::new(NetPilot::new(net.clone(), seed))),
            (None, Mode::Hunt) => Pilot::Hunter(Box::new(Hunter::new(seed))),
            (None, _) => Pilot::Wanderer(Wanderer::new(seed)),
        };
        let watching = mode != Mode::Load;
        tokio::spawn(bot(pilot, watching, url.clone(), Arc::clone(&stats)));
        if (index + 1) % CONNECTS_PER_SECOND == 0 {
            sleep(Duration::from_secs(1)).await;
        }
    }

    tokio::signal::ctrl_c().await.unwrap();
}

async fn bot(mut pilot: Pilot, watching: bool, url: String, stats: Arc<Stats>) {
    let config = WebSocketConfig::default().read_buffer_size(READ_BUFFER);
    let Ok((socket, _)) = connect_async_with_config(&url, Some(config), true).await else {
        stats.failed.fetch_add(1, Ordering::Relaxed);
        return;
    };
    stats.connected.fetch_add(1, Ordering::Relaxed);

    let (mut outgoing, mut incoming) = socket.split();
    let mut feed = Feed::new();
    let mut sequence = 0;
    let mut updated: Option<Instant> = None;
    let mut ticker = interval(Duration::from_micros(1_000_000 / TICK_RATE));

    loop {
        tokio::select! {
            message = incoming.next() => match message {
                Some(Ok(Message::Binary(bytes))) => {
                    stats.received_bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                    stats.received_messages.fetch_add(1, Ordering::Relaxed);
                    let Ok(message) = ServerMessage::decode(bytes) else {
                        continue;
                    };
                    if let Some(server_message::Kind::Delta(_)) = &message.kind {
                        let now = Instant::now();
                        if let Some(before) = updated.replace(now) {
                            stats.pauses.record(now - before);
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
                Some(Ok(_)) => {}
                _ => break,
            },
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
                let bytes = ClientMessage { kind: Some(Kind::Input(input)) }.encode_to_vec();
                if outgoing.send(Message::Binary(bytes.into())).await.is_err() {
                    break;
                }
                stats.sent_messages.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    stats.connected.fetch_sub(1, Ordering::Relaxed);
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
            println!("bots: {summary}");
        }
    }
}
