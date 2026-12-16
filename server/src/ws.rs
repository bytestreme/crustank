use std::sync::Arc;

use axum::{
    body::Bytes,
    extract::{
        RawQuery, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::StatusCode,
    response::{IntoResponse, Response},
};

use crate::{
    READ_BUFFER,
    runtime::{Shared, Visit, fresh},
    stats::Protocol,
    wire,
};

pub async fn play(
    upgrade: WebSocketUpgrade,
    RawQuery(query): RawQuery,
    State(shared): State<Arc<Shared>>,
) -> Response {
    open(
        upgrade,
        Visit::player(shared, Protocol::WebSocket, wire::profile(query.as_deref())),
    )
}

pub async fn watch(upgrade: WebSocketUpgrade, State(shared): State<Arc<Shared>>) -> Response {
    match Visit::spectator(shared, Protocol::WebSocket) {
        Some(visit) => open(upgrade, visit),
        None => StatusCode::SERVICE_UNAVAILABLE.into_response(),
    }
}

fn open(upgrade: WebSocketUpgrade, visit: Visit) -> Response {
    upgrade
        .read_buffer_size(READ_BUFFER)
        .on_upgrade(move |socket| connection(socket, visit))
}

async fn connection(mut socket: WebSocket, visit: Visit) {
    let shared = Arc::clone(&visit.shared);
    if !send(&mut socket, &shared, visit.welcome()).await {
        return;
    }
    visit.begin().await;
    let mut worlds = shared.worlds.subscribe();
    let mut viewer = visit.viewer();
    let mut status = visit.status();

    loop {
        tokio::select! {
            from_client = socket.recv() => match from_client {
                Some(Ok(Message::Binary(bytes))) => {
                    if let Some(request) = wire::request(&bytes)
                        && let Some(answer) = visit.answer(request).await
                        && !send(&mut socket, &shared, answer).await
                    {
                        break;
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
                if let Some(status) = fresh(&mut status)
                    && !send(&mut socket, &shared, status).await
                {
                    break;
                }
            }
        }
    }

    visit.end().await;
}

async fn send(socket: &mut WebSocket, shared: &Shared, bytes: Bytes) -> bool {
    shared.stats.sent(bytes.len());
    socket.send(Message::Binary(bytes)).await.is_ok()
}
