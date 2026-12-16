mod game;
mod view;
mod wire;
mod ws;

use std::{env, sync::Arc};

use axum::{Router, routing::get, serve::ListenerExt};
use crustank_core::State;
use socket2::SockRef;
use tokio::{
    net::TcpListener,
    sync::{mpsc, watch},
};

const DEFAULT_WORLD: i32 = 128;
const DEFAULT_SEED: u64 = 1;
const DEFAULT_PORT: u16 = 3000;
const ACCEPT_QUEUE: i32 = 4096;

#[tokio::main]
async fn main() {
    let world = world();
    let field_tiles = world.map.size as u32;
    println!(
        "world: {field_tiles}x{field_tiles} tiles, {} spawn points",
        world.spawns.len()
    );

    let (worlds, _) = watch::channel(Arc::new(view::World::default()));
    let (events, events_inbox) = mpsc::channel(1024);
    tokio::spawn(game::run(world, events_inbox, worlds.clone()));

    let state = Arc::new(ws::AppState::new(field_tiles, worlds, events));
    tokio::spawn(ws::report(Arc::clone(&state)));
    let app = Router::new()
        .route("/ws", get(ws::handler))
        .with_state(state);

    let port = env::var("PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    SockRef::from(&listener).listen(ACCEPT_QUEUE).unwrap();
    println!("listening on ws://{}/ws", listener.local_addr().unwrap());

    let listener = listener.tap_io(|stream| {
        let _ = stream.set_nodelay(true);
    });
    axum::serve(listener, app).await.unwrap();
}

fn world() -> State {
    let seed = env::var("SEED")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_SEED);

    match env::var("WORLD").as_deref() {
        Ok("classic") => State::default(),
        Ok(size) => State::generated(seed, world_size(size)),
        Err(_) => State::generated(seed, DEFAULT_WORLD),
    }
}

fn world_size(text: &str) -> i32 {
    let size = text.parse().unwrap_or(DEFAULT_WORLD);
    size.clamp(16, 1024) / 2 * 2
}
