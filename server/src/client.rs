use std::{
    cell::Cell,
    io::{self, Read, Write},
    mem,
    rc::Rc,
};

use tungstenite::{
    Error, HandshakeError, Message, WebSocket, accept_hdr_with_config,
    handshake::{
        MidHandshake,
        server::{Callback, ErrorResponse, Request as Upgrade, Response, ServerHandshake},
    },
    http::StatusCode,
    protocol::WebSocketConfig,
};

use crate::{
    READ_BUFFER,
    event_loop::Shared,
    game::{Event, Profile},
    stats::{Protocol, Stats},
    view::{Viewer, World},
    wire::{self, Request},
};

const MESSAGE_LIMIT: usize = 4096;
const MESSAGES_PER_READ: usize = 1024;

pub struct Gone;

struct Doorman(Rc<Cell<Profile>>);

enum Stage<S: Read + Write> {
    Arrived(S),
    Greeting(MidHandshake<ServerHandshake<S, Doorman>>),
    Playing(Box<WebSocket<S>>, Viewer),
    Closed,
}

pub struct Client<S: Read + Write> {
    id: u32,
    profile: Rc<Cell<Profile>>,
    stage: Stage<S>,
}

impl<S: Read + Write> Client<S> {
    pub fn new(id: u32, socket: S) -> Self {
        Self {
            id,
            profile: Rc::default(),
            stage: Stage::Arrived(socket),
        }
    }

    pub fn is_playing(&self) -> bool {
        matches!(self.stage, Stage::Playing(..))
    }

    pub fn socket(&mut self) -> Option<&mut S> {
        match &mut self.stage {
            Stage::Arrived(socket) => Some(socket),
            Stage::Greeting(handshake) => Some(handshake.get_mut().get_mut()),
            Stage::Playing(socket, _) => Some(socket.get_mut()),
            Stage::Closed => None,
        }
    }

    pub fn read(&mut self, events: &mut Vec<Event>, shared: &Shared) -> Result<(), Gone> {
        if !self.is_playing() {
            self.greet()?;
            let Stage::Playing(socket, _) = &mut self.stage else {
                return Ok(());
            };
            events.push(Event::Join(self.id, self.profile.get()));
            shared.stats.connected(Protocol::WebSocket);
            println!("player {} connected", self.id);
            let welcome = wire::welcome(self.id, shared.field_tiles);
            shared.stats.sent(welcome.len());
            unless_blocked(socket.write(Message::Binary(welcome)))?;
        }

        let Stage::Playing(socket, _) = &mut self.stage else {
            return Ok(());
        };
        for _ in 0..MESSAGES_PER_READ {
            match unless_blocked(socket.read())? {
                Some(Message::Binary(bytes)) => match wire::request(&bytes) {
                    Some(Request::Command(command)) => {
                        events.push(Event::Input(self.id, command));
                    }
                    Some(Request::Commands(commands)) => {
                        let id = self.id;
                        events.extend(commands.into_iter().map(|one| Event::Input(id, one)));
                    }
                    Some(Request::Ping { id, last_ms }) => {
                        events.push(Event::Ping(self.id, last_ms));
                        let pong = wire::pong(id);
                        shared.stats.sent(pong.len());
                        unless_blocked(socket.write(Message::Binary(pong)))?;
                    }
                    None => {}
                },
                Some(_) => {}
                None => return Ok(()),
            }
        }
        Err(Gone)
    }

    pub fn show(&mut self, world: &World, stats: &Stats) -> Result<(), Gone> {
        let Stage::Playing(socket, viewer) = &mut self.stage else {
            return Ok(());
        };
        let updates = [viewer.delta(world), viewer.leaderboard(world)];
        for bytes in updates.into_iter().flatten() {
            stats.sent(bytes.len());
            unless_blocked(socket.write(Message::Binary(bytes)))?;
        }
        Ok(())
    }

    pub fn flush(&mut self) -> Result<bool, Gone> {
        let Stage::Playing(socket, _) = &mut self.stage else {
            return Ok(true);
        };
        Ok(unless_blocked(socket.flush())?.is_some())
    }

    fn greet(&mut self) -> Result<(), Gone> {
        let result = match mem::replace(&mut self.stage, Stage::Closed) {
            Stage::Arrived(socket) => {
                let config = WebSocketConfig::default()
                    .read_buffer_size(READ_BUFFER)
                    .max_message_size(Some(MESSAGE_LIMIT))
                    .max_frame_size(Some(MESSAGE_LIMIT));
                let doorman = Doorman(Rc::clone(&self.profile));
                accept_hdr_with_config(socket, doorman, Some(config))
            }
            Stage::Greeting(handshake) => handshake.handshake(),
            Stage::Playing(..) | Stage::Closed => return Err(Gone),
        };
        self.stage = match result {
            Ok(socket) => Stage::Playing(Box::new(socket), Viewer::new(self.id)),
            Err(HandshakeError::Interrupted(handshake)) => Stage::Greeting(handshake),
            Err(HandshakeError::Failure(_)) => return Err(Gone),
        };
        Ok(())
    }
}

fn unless_blocked<T>(result: Result<T, Error>) -> Result<Option<T>, Gone> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(_) => Err(Gone),
    }
}

impl Callback for Doorman {
    fn on_request(self, request: &Upgrade, response: Response) -> Result<Response, ErrorResponse> {
        if request.uri().path() == "/ws" {
            self.0.set(wire::profile(request.uri().query()));
            return Ok(response);
        }
        let mut refusal = ErrorResponse::new(None);
        *refusal.status_mut() = StatusCode::NOT_FOUND;
        Err(refusal)
    }
}
