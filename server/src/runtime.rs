use std::{
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use axum::{
    Router,
    extract::State,
    http::{StatusCode, header::ACCESS_CONTROL_ALLOW_ORIGIN},
    response::{IntoResponse, Response},
    routing::get,
    serve::ListenerExt,
};
use tokio::{
    sync::{mpsc, watch},
    time::interval,
};

use crate::{
    game::{Event, Game, TICK},
    stats::{REPORT, Stats},
    view::World,
    ws, wt,
};

const EVENT_BATCH: usize = 1024;

pub struct Shared {
    pub field_tiles: u32,
    pub worlds: watch::Sender<Arc<World>>,
    pub events: mpsc::Sender<Event>,
    pub stats: Stats,
    last_id: AtomicU32,
    trust: Option<watch::Receiver<wt::Trust>>,
}

impl Shared {
    pub fn next_id(&self) -> u32 {
        self.last_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub async fn join(&self, id: u32) {
        println!("player {id} connected");
        self.stats.connected();
        let _ = self.events.send(Event::Join(id)).await;
    }

    pub async fn leave(&self, id: u32) {
        self.stats.disconnected();
        let _ = self.events.send(Event::Leave(id)).await;
        println!("player {id} disconnected");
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
        trust: door.as_ref().map(wt::Door::trust),
    });
    tokio::spawn(report(Arc::clone(&shared)));
    if let Some(door) = door {
        tokio::spawn(door.accept(Arc::clone(&shared)));
    }

    let app = Router::new()
        .route("/ws", get(ws::handler))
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
