use std::{
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{StatusCode, header::ACCESS_CONTROL_ALLOW_ORIGIN},
    response::{IntoResponse, Response},
    routing::get,
    serve::ListenerExt,
};
use crustank_core::TILE;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch},
    time::interval,
};

use crate::{
    game::{Command, Event, Game, Profile, TICK},
    rules::Rules,
    stats::{Protocol, REPORT, Stats},
    status::Reporter,
    view::{Viewer, World},
    wire::{self, About, Request},
    ws, wt,
};

const EVENT_BATCH: usize = 1024;
const SPECTATORS: usize = 100;
const STATUS: Duration = Duration::from_secs(1);

pub struct Shared {
    pub worlds: watch::Sender<Arc<World>>,
    pub stats: Stats,
    about: About,
    events: mpsc::Sender<Event>,
    last_id: AtomicU32,
    spectators: Arc<Semaphore>,
    status: watch::Sender<Bytes>,
}

type Start = dyn FnOnce(mpsc::Receiver<Event>, watch::Sender<Arc<World>>) + Send;

pub struct Room {
    name: &'static str,
    about: About,
    start: Box<Start>,
}

impl Room {
    pub fn of(game: Game<impl Rules>) -> Self {
        Self {
            name: game.name(),
            about: game.about(),
            start: Box::new(|inbox, worlds| {
                tokio::spawn(play(game, inbox, worlds));
            }),
        }
    }

    fn open(self) -> Arc<Shared> {
        let (worlds, _) = watch::channel(Arc::new(World::default()));
        let (events, inbox) = mpsc::channel(EVENT_BATCH);
        (self.start)(inbox, worlds.clone());
        let shared = Arc::new(Shared {
            about: self.about,
            worlds,
            events,
            stats: Stats::default(),
            last_id: AtomicU32::new(0),
            spectators: Arc::new(Semaphore::new(SPECTATORS)),
            status: watch::Sender::default(),
        });
        tokio::spawn(report(self.name, Arc::clone(&shared)));
        tokio::spawn(tell_status(Arc::clone(&shared)));
        shared
    }
}

#[derive(Clone)]
pub struct Rooms(Arc<Vec<(&'static str, Arc<Shared>)>>);

impl Rooms {
    pub fn find<'a>(&self, path: &'a str) -> Option<(Arc<Shared>, &'a str)> {
        for (name, shared) in self.0.iter() {
            let inside = path
                .strip_prefix('/')
                .and_then(|path| path.strip_prefix(name));
            if let Some(inside) = inside
                && inside.starts_with('/')
            {
                return Some((Arc::clone(shared), inside));
            }
        }
        let (_, first) = self.0.first()?;
        Some((Arc::clone(first), path))
    }
}

pub struct Visit {
    pub shared: Arc<Shared>,
    id: u32,
    protocol: Protocol,
    profile: Profile,
    spectator: Option<OwnedSemaphorePermit>,
}

impl Visit {
    pub fn player(shared: Arc<Shared>, protocol: Protocol, profile: Profile) -> Self {
        Self {
            id: shared.last_id.fetch_add(1, Ordering::Relaxed) + 1,
            protocol,
            profile,
            spectator: None,
            shared,
        }
    }

    pub fn spectator(shared: Arc<Shared>, protocol: Protocol) -> Option<Self> {
        let place = Arc::clone(&shared.spectators).try_acquire_owned().ok()?;
        Some(Self {
            id: 0,
            protocol,
            profile: Profile::default(),
            spectator: Some(place),
            shared,
        })
    }

    pub fn welcome(&self) -> Bytes {
        match self.spectator {
            Some(_) => wire::spectator_welcome(self.shared.about),
            None => wire::welcome(self.id, self.shared.about),
        }
    }

    pub fn viewer(&self) -> Viewer {
        match self.spectator {
            Some(_) => Viewer::of_everything(self.shared.about.field_tiles as i32 * TILE),
            None => Viewer::new(self.id),
        }
    }

    pub fn status(&self) -> watch::Receiver<Bytes> {
        self.shared.status.subscribe()
    }

    pub async fn begin(&self) {
        self.shared.stats.connected(self.protocol);
        if self.spectator.is_none() {
            println!("player {} connected", self.id);
            let event = Event::Join(self.id, self.profile);
            let _ = self.shared.events.send(event).await;
        }
    }

    pub async fn answer(&self, request: Request) -> Option<Bytes> {
        match request {
            Request::Ping { id, last_ms } => {
                self.tell(Event::Ping(self.id, last_ms)).await;
                return Some(wire::pong(id));
            }
            Request::Command(command) => self.obey(command).await,
            Request::Commands(commands) => {
                for command in commands {
                    self.obey(command).await;
                }
            }
        }
        None
    }

    async fn obey(&self, command: Command) {
        self.tell(Event::Input(self.id, command)).await;
    }

    async fn tell(&self, event: Event) {
        if self.spectator.is_none() {
            let _ = self.shared.events.send(event).await;
        }
    }

    pub async fn end(self) {
        self.shared.stats.disconnected(self.protocol);
        if self.spectator.is_none() {
            let _ = self.shared.events.send(Event::Leave(self.id)).await;
            println!("player {} disconnected", self.id);
        }
    }
}

pub fn fresh(status: &mut watch::Receiver<Bytes>) -> Option<Bytes> {
    let is_fresh = status.has_changed().unwrap_or(false);
    is_fresh.then(|| status.borrow_and_update().clone())
}

#[tokio::main]
pub async fn serve(listener: TcpListener, rooms: Vec<Room>, webtransport: Option<wt::Settings>) {
    let rooms = rooms.into_iter().map(|room| (room.name, room.open()));
    let rooms = Rooms(Arc::new(rooms.collect()));
    let door = match webtransport {
        Some(settings) => match wt::Door::open(settings).await {
            Ok(door) => Some(door),
            Err(error) => {
                eprintln!("no WebTransport, only WebSocket: {error}");
                None
            }
        },
        None => None,
    };
    let trust = door.as_ref().map(wt::Door::trust);
    if let Some(door) = door {
        tokio::spawn(door.accept(rooms.clone()));
    }

    let mut app = Router::new().route("/certificate", get(certificate).with_state(trust));
    for (index, (name, shared)) in rooms.0.iter().enumerate() {
        let room = Router::new()
            .route("/ws", get(ws::play))
            .route("/watch", get(ws::watch))
            .with_state(Arc::clone(shared));
        if index == 0 {
            app = app.merge(room.clone());
        }
        app = app.nest(&format!("/{name}"), room);
    }
    listener.set_nonblocking(true).unwrap();
    let listener = tokio::net::TcpListener::from_std(listener)
        .unwrap()
        .tap_io(|stream| {
            let _ = stream.set_nodelay(true);
        });
    axum::serve(listener, app).await.unwrap();
}

async fn certificate(State(trust): State<Option<watch::Receiver<wt::Trust>>>) -> Response {
    let Some(trust) = &trust else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let anyone = [(ACCESS_CONTROL_ALLOW_ORIGIN, "*")];
    match trust.borrow().clone() {
        wt::Trust::ByHash(hash) => (anyone, hash).into_response(),
        wt::Trust::ByAuthority => (StatusCode::NO_CONTENT, anyone).into_response(),
    }
}

async fn play(
    mut game: Game<impl Rules>,
    mut events: mpsc::Receiver<Event>,
    worlds: watch::Sender<Arc<World>>,
) {
    let mut ticker = interval(TICK);
    let mut batch = Vec::with_capacity(EVENT_BATCH);

    loop {
        tokio::select! {
            biased;
            _ = ticker.tick() => {
                worlds.send_replace(game.tick());
            }
            count = events.recv_many(&mut batch, EVENT_BATCH) => {
                if count == 0 {
                    break;
                }
                for event in batch.drain(..) {
                    game.apply(event);
                }
            }
        }
    }
}

async fn tell_status(shared: Arc<Shared>) {
    let mut reporter = Reporter::new();
    let mut ticker = interval(STATUS);

    loop {
        ticker.tick().await;
        let world = Arc::clone(&shared.worlds.borrow());
        let spectators = SPECTATORS - shared.spectators.available_permits();
        let status = reporter.status(&world, spectators, &shared.stats);
        shared.status.send_replace(wire::status(status));
    }
}

async fn report(name: &'static str, shared: Arc<Shared>) {
    let mut ticker = interval(REPORT);

    loop {
        ticker.tick().await;
        shared.stats.report(name);
    }
}

#[cfg(test)]
mod tests {
    use crustank_core::{Direction, Input, Map};
    use crustank_tanks::State;

    use super::*;
    use crate::game::Command;

    #[tokio::test]
    async fn crowd_of_senders_is_not_held_until_the_next_tick() {
        let (events, inbox) = mpsc::channel(8);
        let (worlds, mut published) = watch::channel(Arc::new(World::default()));
        let game = Game::new(State::with_map(Map::empty(64), vec![(0, 0)]));
        tokio::spawn(play(game, inbox, worlds));
        published.changed().await.unwrap();

        let before = published.borrow_and_update().tick;
        for sequence in 1..=10_000 {
            let input = Input {
                direction: Some(Direction::Right),
                fire: false,
                rewind: 0,
            };
            let event = Event::Input(
                1,
                Command {
                    sequence,
                    seen_tick: 0,
                    input,
                },
            );
            assert!(events.send(event).await.is_ok());
        }
        let ticks = published.borrow_and_update().tick - before;

        assert!(ticks < 100, "{ticks} ticks passed");
    }
}
