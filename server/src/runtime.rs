use std::{
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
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
    game::{Command, Event, Game, TICK},
    stats::{REPORT, Stats},
    view::{Viewer, World},
    wire, ws, wt,
};

const EVENT_BATCH: usize = 1024;
const SPECTATORS: usize = 100;

pub struct Shared {
    pub worlds: watch::Sender<Arc<World>>,
    pub stats: Stats,
    field_tiles: u32,
    events: mpsc::Sender<Event>,
    last_id: AtomicU32,
    spectators: Arc<Semaphore>,
    trust: Option<watch::Receiver<wt::Trust>>,
}

pub struct Visit {
    pub shared: Arc<Shared>,
    id: u32,
    spectator: Option<OwnedSemaphorePermit>,
}

impl Visit {
    pub fn player(shared: Arc<Shared>) -> Self {
        Self {
            id: shared.last_id.fetch_add(1, Ordering::Relaxed) + 1,
            spectator: None,
            shared,
        }
    }

    pub fn spectator(shared: Arc<Shared>) -> Option<Self> {
        let place = Arc::clone(&shared.spectators).try_acquire_owned().ok()?;
        Some(Self {
            id: 0,
            spectator: Some(place),
            shared,
        })
    }

    pub fn welcome(&self) -> Bytes {
        match self.spectator {
            Some(_) => wire::spectator_welcome(self.shared.field_tiles),
            None => wire::welcome(self.id, self.shared.field_tiles),
        }
    }

    pub fn viewer(&self) -> Viewer {
        match self.spectator {
            Some(_) => Viewer::of_everything(self.shared.field_tiles as i32 * TILE),
            None => Viewer::new(self.id),
        }
    }

    pub async fn begin(&self) {
        self.shared.stats.connected();
        if self.spectator.is_none() {
            println!("player {} connected", self.id);
            let _ = self.shared.events.send(Event::Join(self.id)).await;
        }
    }

    pub async fn obey(&self, command: Command) {
        if self.spectator.is_none() {
            let event = Event::Input(self.id, command);
            let _ = self.shared.events.send(event).await;
        }
    }

    pub async fn end(self) {
        self.shared.stats.disconnected();
        if self.spectator.is_none() {
            let _ = self.shared.events.send(Event::Leave(self.id)).await;
            println!("player {} disconnected", self.id);
        }
    }
}

#[tokio::main]
pub async fn serve(
    listener: TcpListener,
    game: Game,
    field_tiles: u32,
    webtransport: wt::Settings,
) {
    let (worlds, _) = watch::channel(Arc::new(World::default()));
    let (events, inbox) = mpsc::channel(EVENT_BATCH);
    tokio::spawn(play(game, inbox, worlds.clone()));

    let door = match wt::Door::open(webtransport).await {
        Ok(door) => Some(door),
        Err(error) => {
            eprintln!("no WebTransport, only WebSocket: {error}");
            None
        }
    };
    let shared = Arc::new(Shared {
        field_tiles,
        worlds,
        events,
        stats: Stats::default(),
        last_id: AtomicU32::new(0),
        spectators: Arc::new(Semaphore::new(SPECTATORS)),
        trust: door.as_ref().map(wt::Door::trust),
    });
    tokio::spawn(report(Arc::clone(&shared)));
    if let Some(door) = door {
        tokio::spawn(door.accept(Arc::clone(&shared)));
    }

    let app = Router::new()
        .route("/ws", get(ws::play))
        .route("/watch", get(ws::watch))
        .route("/certificate", get(certificate))
        .with_state(shared);
    listener.set_nonblocking(true).unwrap();
    let listener = tokio::net::TcpListener::from_std(listener)
        .unwrap()
        .tap_io(|stream| {
            let _ = stream.set_nodelay(true);
        });
    axum::serve(listener, app).await.unwrap();
}

async fn certificate(State(shared): State<Arc<Shared>>) -> Response {
    let Some(trust) = &shared.trust else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let anyone = [(ACCESS_CONTROL_ALLOW_ORIGIN, "*")];
    match trust.borrow().clone() {
        wt::Trust::ByHash(hash) => (anyone, hash).into_response(),
        wt::Trust::ByAuthority => (StatusCode::NO_CONTENT, anyone).into_response(),
    }
}

async fn play(
    mut game: Game,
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

async fn report(shared: Arc<Shared>) {
    let mut ticker = interval(REPORT);

    loop {
        ticker.tick().await;
        shared.stats.report();
    }
}

#[cfg(test)]
mod tests {
    use crustank_core::{Direction, Input, Map, State};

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
