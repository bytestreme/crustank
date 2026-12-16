use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
};

use crate::{READ_BUFFER, game::Event, runtime::Shared, view::Viewer, wire};

pub async fn handler(upgrade: WebSocketUpgrade, State(shared): State<Arc<Shared>>) -> Response {
    upgrade
        .read_buffer_size(READ_BUFFER)
        .on_upgrade(move |socket| connection(socket, shared))
}

async fn connection(mut socket: WebSocket, shared: Arc<Shared>) {
    let id = shared.next_id();
    let welcome = wire::welcome(id, shared.field_tiles);
    if !send(&mut socket, &shared, welcome).await {
        return;
    }
    shared.join(id).await;
    let mut worlds = shared.worlds.subscribe();
    let mut viewer = Viewer::new(id);

    loop {
        tokio::select! {
            from_client = socket.recv() => match from_client {
                Some(Ok(Message::Binary(bytes))) => {
                    if let Some(command) = wire::input(&bytes) {
                        let _ = shared.events.send(Event::Input(id, command)).await;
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
                    && !send(&mut socket, &shared, delta).await
                {
                    break;
                }
                if let Some(board) = viewer.leaderboard(&world)
                    && !send(&mut socket, &shared, board).await
                {
                    break;
                }
            }
        }
    }

    shared.leave(id).await;
}

async fn send(socket: &mut WebSocket, shared: &Shared, bytes: Bytes) -> bool {
    shared.stats.sent(bytes.len());
    socket.send(Message::Binary(bytes)).await.is_ok()
}
