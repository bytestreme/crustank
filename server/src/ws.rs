use axum::{
    body::Bytes,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    time::interval,
};

use crate::{
    game::Event,
    view::{Known, World},
    wire,
};

const REPORT_SECONDS: u64 = 5;
const READ_BUFFER: usize = 1024;

pub struct AppState {
    next_id: Mutex<u32>,
    field_tiles: u32,
    worlds: watch::Sender<Arc<World>>,
    events: mpsc::Sender<Event>,
    clients: AtomicU64,
    sent_bytes: AtomicU64,
    sent_messages: AtomicU64,
}

impl AppState {
    pub fn new(
        field_tiles: u32,
        worlds: watch::Sender<Arc<World>>,
        events: mpsc::Sender<Event>,
    ) -> Self {
        Self {
            next_id: Mutex::new(0),
            field_tiles,
            worlds,
            events,
            clients: AtomicU64::new(0),
            sent_bytes: AtomicU64::new(0),
            sent_messages: AtomicU64::new(0),
        }
    }
}

pub async fn handler(upgrade: WebSocketUpgrade, State(state): State<Arc<AppState>>) -> Response {
    upgrade
        .read_buffer_size(READ_BUFFER)
        .on_upgrade(move |socket| connection(socket, state))
}

pub async fn report(state: Arc<AppState>) {
    let mut ticker = interval(Duration::from_secs(REPORT_SECONDS));

    loop {
        ticker.tick().await;
        let bytes = state.sent_bytes.swap(0, Ordering::Relaxed);
        let messages = state.sent_messages.swap(0, Ordering::Relaxed);
        let clients = state.clients.load(Ordering::Relaxed);
        if let (Some(bytes), Some(messages)) =
            (bytes.checked_div(clients), messages.checked_div(clients))
        {
            println!(
                "net: {clients} clients, {} B/s and {} msg/s per client",
                bytes / REPORT_SECONDS,
                messages / REPORT_SECONDS,
            );
        }
    }
}

async fn connection(mut socket: WebSocket, state: Arc<AppState>) {
    let id = next_id(&state.next_id);
    if !send(&mut socket, &state, wire::welcome(id, state.field_tiles)).await {
        return;
    }
    println!("player {id} connected");
    state.clients.fetch_add(1, Ordering::Relaxed);
    let _ = state.events.send(Event::Join(id)).await;
    let mut worlds = state.worlds.subscribe();
    let mut known = Known::default();
    let mut sent_ranking = None;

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

                if let Some(delta) = known.delta(&world, id)
                    && !send(&mut socket, &state, wire::delta(delta)).await
                {
                    break;
                }

                if sent_ranking != Some(world.ranking.version)
                    && world.ranking.places.contains_key(&id)
                {
                    if !send(&mut socket, &state, wire::leaderboard(&world.ranking, id)).await {
                        break;
                    }
                    sent_ranking = Some(world.ranking.version);
                }
            }
        }
    }

    state.clients.fetch_sub(1, Ordering::Relaxed);
    let _ = state.events.send(Event::Leave(id)).await;
    println!("player {id} disconnected");
}

async fn send(socket: &mut WebSocket, state: &AppState, bytes: Bytes) -> bool {
    state
        .sent_bytes
        .fetch_add(bytes.len() as u64, Ordering::Relaxed);
    state.sent_messages.fetch_add(1, Ordering::Relaxed);
    socket.send(Message::Binary(bytes)).await.is_ok()
}

fn next_id(next_id: &Mutex<u32>) -> u32 {
    let mut id = next_id.lock().unwrap();
    *id += 1;
    *id
}
