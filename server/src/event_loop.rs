use std::{
    mem,
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    bell::Bell,
    game::{Event, Game, TICK},
    rules::Rules,
    stats::{REPORT, Stats},
    view::World,
    wire::About,
};

const ACCEPT_PAUSE: Duration = Duration::from_secs(1);

pub type Worker = fn(&Shared, &Door);

pub struct Shared {
    pub about: About,
    pub stats: Stats,
    last_id: AtomicU32,
    events: Mutex<Vec<Event>>,
    world: Mutex<Arc<World>>,
    doors: Vec<Door>,
}

impl Shared {
    pub fn new(about: About, threads: usize) -> Self {
        Self {
            about,
            stats: Stats::default(),
            last_id: AtomicU32::new(0),
            events: Mutex::default(),
            world: Mutex::default(),
            doors: (0..threads).map(|_| Door::new()).collect(),
        }
    }

    pub fn next_id(&self) -> u32 {
        self.last_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub fn world(&self) -> Arc<World> {
        Arc::clone(&self.world.lock().unwrap())
    }

    pub fn hand_over(&self, events: &mut Vec<Event>) {
        if !events.is_empty() {
            self.events.lock().unwrap().append(events);
        }
    }

    fn publish(&self, world: Arc<World>) {
        *self.world.lock().unwrap() = world;
        for door in &self.doors {
            door.bell.ring();
        }
    }
}

pub struct Door {
    pub bell: Bell,
    arrivals: Mutex<Vec<TcpStream>>,
}

impl Door {
    fn new() -> Self {
        Self {
            bell: Bell::new().expect("eventfd is available"),
            arrivals: Mutex::default(),
        }
    }

    pub fn arrivals(&self) -> Vec<TcpStream> {
        mem::take(&mut *self.arrivals.lock().unwrap())
    }

    fn enter(&self, stream: TcpStream) {
        self.arrivals.lock().unwrap().push(stream);
        self.bell.ring();
    }
}

pub fn serve(listener: TcpListener, game: Game<impl Rules>, worker: Worker) {
    let name = game.name();
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let shared = Shared::new(game.about(), threads);

    thread::scope(|scope| {
        for door in &shared.doors {
            scope.spawn(|| worker(&shared, door));
        }
        scope.spawn(|| play(game, &shared));
        scope.spawn(|| report(name, &shared.stats));
        accept(&listener, &shared.doors);
    });
}

fn accept(listener: &TcpListener, doors: &[Door]) {
    let mut doors = doors.iter().cycle();
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nodelay(true);
                if let Some(door) = doors.next() {
                    door.enter(stream);
                }
            }
            Err(error) => {
                eprintln!("cannot accept a connection: {error}");
                thread::sleep(ACCEPT_PAUSE);
            }
        }
    }
}

fn play(mut game: Game<impl Rules>, shared: &Shared) {
    let mut events = Vec::new();
    let mut next = Instant::now();
    loop {
        mem::swap(&mut events, &mut *shared.events.lock().unwrap());
        for event in events.drain(..) {
            game.apply(event);
        }
        shared.publish(game.tick());

        let now = Instant::now();
        next = (next + TICK).max(now);
        thread::sleep(next - now);
    }
}

fn report(name: &str, stats: &Stats) {
    loop {
        thread::sleep(REPORT);
        stats.report(name);
    }
}

#[cfg(test)]
mod tests {
    use crustank_core::{Inputs, Map};
    use crustank_protocol::{ServerMessage, server_message::Kind};
    use crustank_tanks::State;
    use prost::Message as _;
    use tungstenite::{Message, WebSocket, client};

    use super::*;
    use crate::{epoll, uring};

    const SIZE: i32 = 64;
    const TICKS: u64 = 20_000;
    const ABOUT: About = About {
        game: State::GAME,
        field_tiles: SIZE as u32,
    };

    fn world(tick: u64) -> Arc<World> {
        let mut state = State::with_map(Map::empty(SIZE), vec![(0, 0)]);
        state.add_tank(1);
        state.step(&Inputs::new());
        let world = World {
            tick,
            size: SIZE,
            tiles: Arc::new(state.map.tiles.clone()),
            chunk_versions: Arc::new(vec![tick as u32; 16]),
            scene: state.scene(),
            ..World::default()
        };
        Arc::new(world)
    }

    fn join(shared: &Shared) -> WebSocket<TcpStream> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let player = thread::spawn(move || {
            let stream = TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            client(format!("ws://{address}/ws"), stream).unwrap().0
        });
        shared.doors[0].enter(listener.accept().unwrap().0);
        player.join().unwrap()
    }

    fn next_tick(player: &mut WebSocket<TcpStream>) -> Option<u64> {
        let Message::Binary(bytes) = player.read().unwrap() else {
            return None;
        };
        match ServerMessage::decode(bytes).unwrap().kind {
            Some(Kind::Delta(delta)) => Some(u64::from(delta.tick)),
            _ => None,
        }
    }

    #[test]
    fn stuck_player_skips_ticks_and_then_catches_up() {
        for worker in [epoll::run as Worker, uring::run] {
            let shared: &Shared = Box::leak(Box::new(Shared::new(ABOUT, 1)));
            thread::spawn(move || worker(shared, &shared.doors[0]));
            let mut player = join(shared);

            for tick in 1..=TICKS {
                shared.publish(world(tick));
            }
            thread::spawn(move || {
                for tick in TICKS + 1..TICKS + 5000 {
                    shared.publish(world(tick));
                    thread::sleep(Duration::from_millis(1));
                }
            });

            let mut last = 0;
            while last <= TICKS {
                if let Some(tick) = next_tick(&mut player) {
                    assert!(tick > last, "tick {tick} after {last}");
                    last = tick;
                }
            }
        }
    }

    #[test]
    fn player_who_vanishes_is_reported_once() {
        for worker in [epoll::run as Worker, uring::run] {
            let shared: &Shared = Box::leak(Box::new(Shared::new(ABOUT, 1)));
            thread::spawn(move || worker(shared, &shared.doors[0]));
            for _ in 0..50 {
                drop(join(shared));
            }

            let deadline = Instant::now() + Duration::from_secs(5);
            let mut tick = 0;
            let left = loop {
                tick += 1;
                shared.publish(world(tick));
                thread::sleep(Duration::from_millis(5));
                let events = shared.events.lock().unwrap();
                let left = events
                    .iter()
                    .filter(|event| matches!(event, Event::Leave(_)))
                    .count();
                if left >= 50 || Instant::now() > deadline {
                    break left;
                }
            };

            assert_eq!(left, 50);
        }
    }
}
