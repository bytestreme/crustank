#[cfg(target_os = "linux")]
mod bell;
#[cfg(target_os = "linux")]
mod buffers;
#[cfg(target_os = "linux")]
mod client;
#[cfg(target_os = "linux")]
mod epoll;
#[cfg(target_os = "linux")]
mod event_loop;
mod game;
mod rules;
mod runtime;
mod stats;
mod status;
mod tanks;
#[cfg(target_os = "linux")]
mod uring;
mod view;
mod wire;
mod ws;
mod wt;

use std::{
    env,
    net::{IpAddr, SocketAddr, TcpListener},
    process,
};

use crustank_tanks::State;
use socket2::SockRef;

use crate::{game::Game, rules::Rules};

const DEFAULT_WORLD: i32 = 128;
const DEFAULT_SEED: u64 = 1;
const DEFAULT_HOST: &str = "127.0.0.1";
const DEFAULT_PORT: u16 = 3000;
const ACCEPT_QUEUE: i32 = 4096;
const READ_BUFFER: usize = 1024;

#[derive(Debug, Clone, Copy)]
enum Transport {
    Tokio,
    #[cfg(target_os = "linux")]
    Epoll,
    #[cfg(target_os = "linux")]
    IoUring,
}

impl Transport {
    fn named(name: &str) -> Option<Self> {
        match name {
            "tokio" => Some(Self::Tokio),
            #[cfg(target_os = "linux")]
            "epoll" => Some(Self::Epoll),
            #[cfg(target_os = "linux")]
            "io_uring" => Some(Self::IoUring),
            _ => None,
        }
    }

    fn serve(
        self,
        listener: TcpListener,
        game: Game<impl Rules>,
        field_tiles: u32,
        webtransport: Option<wt::Settings>,
    ) {
        match self {
            Self::Tokio => runtime::serve(listener, game, field_tiles, webtransport),
            #[cfg(target_os = "linux")]
            Self::Epoll => event_loop::serve(listener, game, field_tiles, epoll::run),
            #[cfg(target_os = "linux")]
            Self::IoUring => event_loop::serve(listener, game, field_tiles, uring::run),
        }
    }
}

fn main() {
    let name = env::var("TRANSPORT").unwrap_or_else(|_| "tokio".to_string());
    let Some(transport) = Transport::named(&name) else {
        eprintln!("unknown transport {name}: use tokio, or epoll and io_uring on Linux");
        process::exit(2);
    };

    let world = world();
    let field_tiles = world.map.size as u32;
    println!(
        "world: {field_tiles}x{field_tiles} tiles, {} spawn points",
        world.spawns.len()
    );

    let port = env::var("PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    let host = env::var("HOST").unwrap_or_else(|_| DEFAULT_HOST.to_string());
    let Ok(host) = host.parse::<IpAddr>() else {
        eprintln!("HOST must be an IP address, got {host}");
        process::exit(2);
    };
    let listener = TcpListener::bind((host, port)).unwrap();
    SockRef::from(&listener).listen(ACCEPT_QUEUE).unwrap();
    println!(
        "listening on ws://{}/ws, transport {name}",
        listener.local_addr().unwrap()
    );

    let webtransport = webtransport_address(listener.local_addr().unwrap());
    let webtransport = wt::Settings::bind(webtransport, certificate_files())
        .inspect_err(|error| eprintln!("no WebTransport, only WebSocket: {error}"))
        .ok();
    transport.serve(listener, Game::new(world), field_tiles, webtransport);
}

fn webtransport_address(default: SocketAddr) -> SocketAddr {
    let Ok(address) = env::var("WEBTRANSPORT") else {
        return default;
    };
    address.parse().unwrap_or_else(|_| {
        eprintln!("WEBTRANSPORT must be an address with a port, got {address}");
        process::exit(2);
    })
}

fn certificate_files() -> Option<wt::Files> {
    Some(wt::Files {
        certificate: env::var_os("CERTIFICATE")?.into(),
        key: env::var_os("CERTIFICATE_KEY")?.into(),
    })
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

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpStream,
        thread,
        time::{Duration, Instant},
    };

    use crustank_core::Map;
    use crustank_protocol::{
        ClientMessage, Delta, Direction, Input, ServerMessage, Welcome, client_message,
        server_message::Kind,
    };
    use prost::Message as _;
    use tungstenite::{Message, WebSocket, client};

    use super::*;

    const SIZE: u32 = 64;

    fn transports() -> Vec<Transport> {
        ["tokio", "epoll", "io_uring"]
            .into_iter()
            .filter_map(Transport::named)
            .collect()
    }

    fn start(transport: Transport) -> SocketAddr {
        let world = State::with_map(Map::empty(SIZE as i32), vec![(0, 0), (64, 64)]);
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || transport.serve(listener, Game::new(world), SIZE, None));
        address
    }

    struct Player {
        socket: WebSocket<TcpStream>,
        welcome: Welcome,
    }

    impl Player {
        fn join(address: SocketAddr) -> Self {
            let stream = TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let (mut socket, _) = client(format!("ws://{address}/ws"), stream).unwrap();
            let Some(Kind::Welcome(welcome)) = receive(&mut socket) else {
                panic!("welcome comes first");
            };
            Self { socket, welcome }
        }

        fn id(&self) -> u32 {
            self.welcome.id
        }

        fn drive(&mut self, direction: Direction, sequence: u32) {
            let input = Input {
                direction: Some(direction as i32),
                fire: false,
                sequence,
                seen_tick: 0,
            };
            let message = ClientMessage {
                kind: Some(client_message::Kind::Input(input)),
            };
            let bytes = message.encode_to_vec();
            self.socket.send(Message::Binary(bytes.into())).unwrap();
        }

        fn wait_for(&mut self, what: impl Fn(&Delta) -> bool) -> Delta {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Some(Kind::Delta(delta)) = receive(&mut self.socket)
                    && what(&delta)
                {
                    return delta;
                }
            }
            panic!("did not see it in time");
        }

        fn wait_for_tank(&mut self, id: u32) {
            self.wait_for(|delta| delta.tanks.iter().any(|tank| tank.id == id));
        }
    }

    fn receive(socket: &mut WebSocket<TcpStream>) -> Option<Kind> {
        match socket.read().unwrap() {
            Message::Binary(bytes) => ServerMessage::decode(bytes).unwrap().kind,
            _ => None,
        }
    }

    #[test]
    fn player_is_welcomed_and_sees_own_tank() {
        for transport in transports() {
            let mut player = Player::join(start(transport));

            assert_eq!(player.welcome.field_tiles, SIZE, "{transport:?}");
            player.wait_for_tank(player.id());
        }
    }

    #[test]
    fn command_is_confirmed_and_moves_the_tank() {
        for transport in transports() {
            let mut player = Player::join(start(transport));
            let id = player.id();
            player.wait_for_tank(id);

            player.drive(Direction::Right, 41);

            let delta = player.wait_for(|delta| delta.ack == 41);
            assert!(
                delta.tanks.iter().any(|tank| tank.id == id),
                "{transport:?}"
            );
        }
    }

    #[test]
    fn players_see_each_other_come_and_go() {
        for transport in transports() {
            let address = start(transport);
            let mut first = Player::join(address);
            let second = Player::join(address);
            let id = second.id();

            first.wait_for_tank(id);
            drop(second);

            first.wait_for(|delta| delta.gone_tanks.contains(&id));
        }
    }

    #[test]
    fn leaderboard_lists_the_player() {
        for transport in transports() {
            let mut player = Player::join(start(transport));
            let deadline = Instant::now() + Duration::from_secs(5);

            let board = loop {
                assert!(Instant::now() < deadline, "{transport:?}");
                if let Some(Kind::Leaderboard(board)) = receive(&mut player.socket) {
                    break board;
                }
            };

            assert_eq!(board.own.unwrap().id, player.id(), "{transport:?}");
        }
    }

    #[test]
    fn only_the_game_path_is_served() {
        for transport in transports() {
            let address = start(transport);
            let stream = TcpStream::connect(address).unwrap();

            let refused = client(format!("ws://{address}/other"), stream);

            assert!(refused.is_err(), "{transport:?}");
        }
    }

    #[test]
    fn handshake_may_arrive_in_pieces() {
        for transport in transports() {
            let address = start(transport);
            let mut stream = TcpStream::connect(address).unwrap();
            let request = format!(
                "GET /ws HTTP/1.1\r\nHost: {address}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
                 Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            );
            let (start, end) = request.split_at(50);

            stream.write_all(start.as_bytes()).unwrap();
            thread::sleep(Duration::from_millis(50));
            stream.write_all(end.as_bytes()).unwrap();

            let mut answer = [0; 12];
            stream.read_exact(&mut answer).unwrap();
            assert_eq!(&answer, b"HTTP/1.1 101", "{transport:?}");
        }
    }

    #[test]
    fn player_who_does_not_read_does_not_hold_others() {
        for transport in transports() {
            let address = start(transport);
            let mut silent = Player::join(address);
            let mut player = Player::join(address);
            let first = player.wait_for(|_| true).tick;

            for sequence in 1..=60 {
                silent.drive(Direction::Right, sequence);
            }
            let started = Instant::now();
            player.wait_for(|delta| delta.tick >= first + 30);

            assert!(started.elapsed() < Duration::from_secs(2), "{transport:?}");
        }
    }
}
