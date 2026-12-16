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
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
    routing::get,
    serve::ListenerExt,
};
use tokio::{
    sync::{mpsc, watch},
    time::interval,
};

use crate::{
    READ_BUFFER,
    game::{Event, Game, TICK},
    stats::{REPORT, Stats},
    view::{Viewer, World},
    wire,
};

const EVENT_BATCH: usize = 1024;

struct AppState {
    last_id: AtomicU32,
    field_tiles: u32,
    worlds: watch::Sender<Arc<World>>,
    events: mpsc::Sender<Event>,
    stats: Stats,
}

#[tokio::main]
pub async fn serve(listener: TcpListener, game: Game, field_tiles: u32) {
    let (worlds, _) = watch::channel(Arc::new(World::default()));
    let (events, inbox) = mpsc::channel(EVENT_BATCH);
    tokio::spawn(play(game, inbox, worlds.clone()));

    let state = Arc::new(AppState {
        last_id: AtomicU32::new(0),
        field_tiles,
        worlds,
        events,
        stats: Stats::default(),
    });
    tokio::spawn(report(Arc::clone(&state)));
    let app = Router::new().route("/ws", get(handler)).with_state(state);

    listener.set_nonblocking(true).unwrap();
    let listener = tokio::net::TcpListener::from_std(listener)
        .unwrap()
        .tap_io(|stream| {
            let _ = stream.set_nodelay(true);
        });
    axum::serve(listener, app).await.unwrap();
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

async fn report(state: Arc<AppState>) {
    let mut ticker = interval(REPORT);

    loop {
        ticker.tick().await;
        state.stats.report();
    }
}

async fn handler(upgrade: WebSocketUpgrade, State(state): State<Arc<AppState>>) -> Response {
    upgrade
        .read_buffer_size(READ_BUFFER)
        .on_upgrade(move |socket| connection(socket, state))
}

async fn connection(mut socket: WebSocket, state: Arc<AppState>) {
    let id = state.last_id.fetch_add(1, Ordering::Relaxed) + 1;
    if !send(&mut socket, &state, wire::welcome(id, state.field_tiles)).await {
        return;
    }
    println!("player {id} connected");
    state.stats.connected();
    let _ = state.events.send(Event::Join(id)).await;
    let mut worlds = state.worlds.subscribe();
    let mut viewer = Viewer::new(id);

    loop {
        tokio::select! {
            from_client = socket.recv() => match from_client {
                Some(Ok(Message::Binary(bytes))) => {
                    if let Some(command) = wire::input(&bytes) {
                        let _ = state.events.send(Event::Input(id, command)).await;
                    }
                }
                Some(Ok(_)) => {}
                _ => break,
            },
            changed = worlds.changed() => {
                if changed.is_err() {
                    break;
                }
                let world = Arc::clone(&worlds.borrow_and_update());

                if let Some(delta) = viewer.delta(&world)
                    && !send(&mut socket, &state, delta).await
                {
                    break;
                }
                if let Some(board) = viewer.leaderboard(&world)
                    && !send(&mut socket, &state, board).await
                {
                    break;
                }
            }
        }
    }

    state.stats.disconnected();
    let _ = state.events.send(Event::Leave(id)).await;
    println!("player {id} disconnected");
}

async fn send(socket: &mut WebSocket, state: &AppState, bytes: Bytes) -> bool {
    state.stats.sent(bytes.len());
    socket.send(Message::Binary(bytes)).await.is_ok()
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
