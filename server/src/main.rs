#[cfg(target_os = "linux")]
mod bell;
mod bombers;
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

use socket2::SockRef;

use crate::{game::Game, rules::Rules, runtime::Room};

const GAMES: [&str; 2] = ["tanks", "bombers"];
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
        webtransport: Option<wt::Settings>,
    ) {
        match self {
            Self::Tokio => runtime::serve(listener, vec![Room::of(game)], webtransport),
            #[cfg(target_os = "linux")]
            Self::Epoll => event_loop::serve(listener, game, epoll::run),
            #[cfg(target_os = "linux")]
            Self::IoUring => event_loop::serve(listener, game, uring::run),
        }
    }
}

fn main() {
    let name = env::var("TRANSPORT").unwrap_or_else(|_| "tokio".to_string());
    let Some(transport) = Transport::named(&name) else {
        eprintln!("unknown transport {name}: use tokio, or epoll and io_uring on Linux");
        process::exit(2);
    };

    let serves_both = matches!(transport, Transport::Tokio);
    let everything = if serves_both {
        "tanks,bombers"
    } else {
        "tanks"
    };
    let games = env::var("GAME").unwrap_or_else(|_| everything.to_string());
    let games: Vec<&str> = games.split(',').collect();
    if let Some(game) = games.iter().find(|game| !GAMES.contains(game)) {
        eprintln!("unknown game {game}: use tanks, bombers or both with a comma");
        process::exit(2);
    }
    if games.len() > 1 && !serves_both {
        eprintln!("transport {name} serves one game at a time");
        process::exit(2);
    }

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
    match games.as_slice() {
        ["tanks"] => transport.serve(listener, announced(tanks_world()), webtransport),
        ["bombers"] => transport.serve(listener, announced(bombers_world()), webtransport),
        several => {
            let rooms = several.iter().map(|&game| match game {
                "bombers" => Room::of(announced(bombers_world())),
                _ => Room::of(announced(tanks_world())),
            });
            runtime::serve(listener, rooms.collect(), webtransport);
        }
    }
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

fn announced<R: Rules>(rules: R) -> Game<R> {
    let size = rules.map().size;
    println!("{}: a world of {size}x{size} tiles", R::NAME);
    Game::new(rules)
}

fn tanks_world() -> crustank_tanks::State {
    if env::var("WORLD").as_deref() == Ok("classic") {
        return crustank_tanks::State::default();
    }
    crustank_tanks::State::generated(seed(), world_size("WORLD"))
}

fn bombers_world() -> crustank_bombers::State {
    crustank_bombers::State::generated(seed(), world_size("BOMBERS_WORLD"))
}

fn seed() -> u64 {
    env::var("SEED")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_SEED)
}

fn world_size(setting: &str) -> i32 {
    let size = env::var(setting)
        .or_else(|_| env::var("WORLD"))
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(DEFAULT_WORLD);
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
        self as protocol, ClientMessage, Delta, Direction, Input, ServerMessage, Welcome,
        client_message, server_message::Kind,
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

    const SPAWNS: [(i32, i32); 2] = [(0, 0), (64, 64)];

    fn start(transport: Transport) -> SocketAddr {
        let map = Map::empty(SIZE as i32);
        start_game(
            transport,
            crustank_tanks::State::with_map(map, SPAWNS.to_vec()),
        )
    }

    fn start_game(transport: Transport, rules: impl Rules) -> SocketAddr {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || transport.serve(listener, Game::new(rules), None));
        address
    }

    struct Player {
        socket: WebSocket<TcpStream>,
        welcome: Welcome,
    }

    impl Player {
        fn join(address: SocketAddr) -> Self {
            Self::enter(address, "/ws")
        }

        fn enter(address: SocketAddr, path: &str) -> Self {
            let stream = TcpStream::connect(address).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let (mut socket, _) = client(format!("ws://{address}{path}"), stream).unwrap();
            let Some(Kind::Welcome(welcome)) = receive(&mut socket) else {
                panic!("welcome comes first");
            };
            Self { socket, welcome }
        }

        fn id(&self) -> u32 {
            self.welcome.id
        }

        fn drive(&mut self, direction: Direction, sequence: u32) {
            self.press(Some(direction), false, sequence);
        }

        fn press(&mut self, direction: Option<Direction>, fire: bool, sequence: u32) {
            let input = Input {
                direction: direction.map(|direction| direction as i32),
                fire,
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
            self.wait_for(|delta| delta.bodies.iter().any(|tank| tank.id == id));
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
                delta.bodies.iter().any(|tank| tank.id == id),
                "{transport:?}"
            );
        }
    }

    #[test]
    fn bombers_place_a_bomb_and_see_it_explode() {
        for transport in transports() {
            let map = Map::empty(SIZE as i32);
            let rules = crustank_bombers::State::with_map(map, SPAWNS.to_vec(), 1);
            let mut player = Player::join(start_game(transport, rules));
            let id = player.id();
            assert_eq!(player.welcome.game(), protocol::Game::Bombers);
            assert!(player.wait_for(|delta| delta.kit.is_some()).kit.is_some());

            player.press(None, true, 1);
            player.press(None, false, 2);
            let bomb = player.wait_for(|delta| !delta.bombs.is_empty()).bombs[0];
            let end = player.wait_for(|delta| !delta.blasts.is_empty());

            assert_eq!(end.tick, bomb.explodes_at + 1, "{transport:?}");
            assert!(end.gone_things.contains(&bomb.id), "{transport:?}");
            assert!(end.gone_bodies.contains(&id), "{transport:?}");
        }
    }

    #[test]
    fn both_games_run_side_by_side() {
        let map = || Map::empty(SIZE as i32);
        let tanks = crustank_tanks::State::with_map(map(), SPAWNS.to_vec());
        let bombers = crustank_bombers::State::with_map(map(), SPAWNS.to_vec(), 1);
        let rooms = vec![Room::of(Game::new(tanks)), Room::of(Game::new(bombers))];
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || runtime::serve(listener, rooms, None));

        let by_default = Player::join(address);
        let tanks = Player::enter(address, "/tanks/ws");
        let mut bombers = Player::enter(address, "/bombers/ws");

        assert_eq!(by_default.welcome.game(), protocol::Game::Tanks);
        assert_eq!(tanks.welcome.game(), protocol::Game::Tanks);
        assert_eq!(bombers.welcome.game(), protocol::Game::Bombers);
        assert_eq!((by_default.id(), tanks.id(), bombers.id()), (1, 2, 1));
        bombers.press(None, true, 1);
        bombers.wait_for(|delta| !delta.bombs.is_empty());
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

            first.wait_for(|delta| delta.gone_bodies.contains(&id));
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
