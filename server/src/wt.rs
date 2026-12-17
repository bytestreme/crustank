use std::{
    error::Error,
    io,
    net::{SocketAddr, UdpSocket},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use axum::body::Bytes;
use socket2::SockRef;
use tokio::{
    sync::{mpsc, watch},
    task::JoinHandle,
    time::{Instant, interval_at},
};
use wtransport::{
    Connection, Endpoint, Identity, SendStream, ServerConfig,
    config::QuicTransportConfig,
    endpoint::{IncomingSession, endpoint_side::Server},
    error::SendDatagramError,
};

use crate::{
    runtime::{Rooms, Visit, fresh},
    stats::Protocol,
    wire,
};

const PLAY: &str = "/wt";
const WATCH: &str = "/wt/watch";
const NAMES: [&str; 2] = ["localhost", "127.0.0.1"];
const SOCKET_BUFFER: usize = 4 * 1024 * 1024;
const WAITING_DATAGRAMS: usize = 8 * 1024;
const WAITING_MESSAGES: usize = 4;
const KEEP_ALIVE: Duration = Duration::from_secs(3);
const SILENCE: Duration = Duration::from_secs(10);
const OWN_RENEWAL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const FILES_RENEWAL: Duration = Duration::from_secs(60 * 60);

#[derive(Debug)]
pub struct Settings {
    socket: UdpSocket,
    files: Option<Files>,
}

impl Settings {
    pub fn bind(address: SocketAddr, files: Option<Files>) -> io::Result<Self> {
        let socket = UdpSocket::bind(address)?;
        let options = SockRef::from(&socket);
        let _ = options.set_recv_buffer_size(SOCKET_BUFFER);
        let _ = options.set_send_buffer_size(SOCKET_BUFFER);
        Ok(Self { socket, files })
    }
}

#[derive(Debug, Clone)]
pub struct Files {
    pub certificate: PathBuf,
    pub key: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trust {
    ByHash(String),
    ByAuthority,
}

pub struct Door {
    endpoint: Endpoint<Server>,
    files: Option<Files>,
    fingerprint: String,
    trust: watch::Sender<Trust>,
}

impl Door {
    pub async fn open(settings: Settings) -> Result<Self, Box<dyn Error>> {
        let identity = identity(settings.files.as_ref()).await?;
        let fingerprint = fingerprint(&identity);
        let config = ServerConfig::builder()
            .with_bind_socket(settings.socket)
            .with_custom_transport(identity, transport()?)
            .build();
        let trust = match settings.files {
            Some(_) => Trust::ByAuthority,
            None => Trust::ByHash(fingerprint.clone()),
        };
        Ok(Self {
            endpoint: Endpoint::server(config)?,
            files: settings.files,
            fingerprint,
            trust: watch::Sender::new(trust),
        })
    }

    pub fn trust(&self) -> watch::Receiver<Trust> {
        self.trust.subscribe()
    }

    pub async fn accept(mut self, rooms: Rooms) {
        let first = Instant::now() + self.renewal();
        let mut renewal = interval_at(first, self.renewal());
        loop {
            tokio::select! {
                session = self.endpoint.accept() => {
                    tokio::spawn(greet(session, rooms.clone()));
                }
                _ = renewal.tick() => {
                    if let Err(error) = self.renew().await {
                        eprintln!("the WebTransport certificate stays old: {error}");
                    }
                }
            }
        }
    }

    fn renewal(&self) -> Duration {
        match self.files {
            Some(_) => FILES_RENEWAL,
            None => OWN_RENEWAL,
        }
    }

    async fn renew(&mut self) -> Result<(), Box<dyn Error>> {
        let identity = identity(self.files.as_ref()).await?;
        let fingerprint = fingerprint(&identity);
        if fingerprint == self.fingerprint {
            return Ok(());
        }
        let config = ServerConfig::builder()
            .with_bind_default(0)
            .with_custom_transport(identity, transport()?)
            .build();
        self.endpoint.reload_config(config, false)?;
        if self.files.is_none() {
            self.trust.send_replace(Trust::ByHash(fingerprint.clone()));
        }
        self.fingerprint = fingerprint;
        println!("the WebTransport certificate is renewed");
        Ok(())
    }
}

async fn identity(files: Option<&Files>) -> Result<Identity, Box<dyn Error>> {
    Ok(match files {
        Some(files) => Identity::load_pemfiles(&files.certificate, &files.key).await?,
        None => Identity::self_signed(NAMES)?,
    })
}

fn fingerprint(identity: &Identity) -> String {
    let hash = identity.certificate_chain().as_slice()[0].hash();
    hash.as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn transport() -> Result<QuicTransportConfig, Box<dyn Error>> {
    let mut transport = QuicTransportConfig::default();
    transport
        .datagram_send_buffer_size(WAITING_DATAGRAMS)
        .keep_alive_interval(Some(KEEP_ALIVE))
        .max_idle_timeout(Some(SILENCE.try_into()?));
    Ok(transport)
}

async fn greet(session: IncomingSession, rooms: Rooms) {
    let Ok(request) = session.await else {
        return;
    };
    let (path, query) = match request.path().split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (request.path(), None),
    };
    let Some((shared, path)) = rooms.find(path) else {
        return request.not_found().await;
    };
    let visit = match path {
        PLAY => Visit::player(shared, Protocol::WebTransport, wire::profile(query)),
        WATCH => match Visit::spectator(shared, Protocol::WebTransport) {
            Some(visit) => visit,
            None => return request.too_many_requests().await,
        },
        _ => return request.not_found().await,
    };
    let Ok(connection) = request.accept().await else {
        return;
    };
    let Ok(stream) = open_stream(&connection).await else {
        return;
    };

    let (reliable, messages) = mpsc::channel(WAITING_MESSAGES);
    tokio::spawn(write_all(stream, messages));
    if reliable.send(visit.welcome()).await.is_err() {
        return;
    }
    visit.begin().await;
    serve(&visit, connection, reliable).await;
    visit.end().await;
}

async fn serve(visit: &Visit, connection: Connection, reliable: mpsc::Sender<Bytes>) {
    let shared = &visit.shared;
    let connection = Arc::new(connection);
    let mut worlds = shared.worlds.subscribe();
    let mut viewer = visit.viewer();
    let mut status = visit.status();
    let mut large: Option<JoinHandle<()>> = None;

    loop {
        tokio::select! {
            datagram = connection.receive_datagram() => {
                let Ok(datagram) = datagram else {
                    break;
                };
                if let Some(request) = wire::request(&datagram)
                    && let Some(answer) = visit.answer(request).await
                {
                    let _ = connection.send_datagram(&answer);
                }
            }
            changed = worlds.changed() => {
                if changed.is_err() {
                    break;
                }
                let world = Arc::clone(&worlds.borrow_and_update());

                if let Some(snapshot) = viewer.snapshot(&world) {
                    let room = connection.quic_connection().datagram_send_buffer_space();
                    let sent = if room < snapshot.len() {
                        None
                    } else {
                        Some(connection.send_datagram(&snapshot))
                    };
                    match sent {
                        Some(Ok(())) => shared.stats.sent(snapshot.len()),
                        Some(Err(SendDatagramError::TooLarge))
                            if large.as_ref().is_none_or(JoinHandle::is_finished) =>
                        {
                            shared.stats.sent(snapshot.len());
                            let connection = Arc::clone(&connection);
                            large = Some(tokio::spawn(send_alone(connection, snapshot)));
                        }
                        Some(Err(SendDatagramError::TooLarge)) | None => viewer.hold_back(),
                        Some(Err(_)) => break,
                    }
                }
                if let Ok(place) = reliable.try_reserve()
                    && let Some(walls) = viewer.walls(&world)
                {
                    shared.stats.sent(walls.len());
                    place.send(walls);
                }
                if let Ok(place) = reliable.try_reserve()
                    && let Some(board) = viewer.leaderboard(&world)
                {
                    shared.stats.sent(board.len());
                    place.send(board);
                }
                if let Ok(place) = reliable.try_reserve()
                    && let Some(status) = fresh(&mut status)
                {
                    shared.stats.sent(status.len());
                    place.send(status);
                }
            }
        }
    }
}

async fn open_stream(connection: &Connection) -> Result<SendStream, Box<dyn Error + Send + Sync>> {
    Ok(connection.open_uni().await?.await?)
}

async fn send_alone(connection: Arc<Connection>, message: Bytes) {
    if let Ok(mut stream) = open_stream(&connection).await
        && write(&mut stream, &message).await
    {
        let _ = stream.finish().await;
    }
}

async fn write_all(mut stream: SendStream, mut messages: mpsc::Receiver<Bytes>) {
    while let Some(message) = messages.recv().await {
        if !write(&mut stream, &message).await {
            break;
        }
    }
}

async fn write(stream: &mut SendStream, message: &[u8]) -> bool {
    let length = (message.len() as u32).to_be_bytes();
    stream.write_all(&length).await.is_ok() && stream.write_all(message).await.is_ok()
}

#[cfg(test)]
mod tests {
    use std::{net::TcpListener, thread};

    use crustank_core::Map;
    use crustank_protocol::{
        ClientMessage, Direction, Input, Inputs, Pilot, ServerMessage, client_message,
        server_message::Kind,
    };
    use crustank_tanks::State;
    use prost::Message as _;
    use tokio::time::timeout;
    use wtransport::{
        ClientConfig, RecvStream, endpoint::endpoint_side::Client, tls::Sha256Digest,
    };

    use super::*;
    use crate::{
        game::Game,
        runtime::{self, Room},
    };

    const SIZE: i32 = 64;
    const PATIENCE: Duration = Duration::from_secs(5);

    struct Player {
        _endpoint: Endpoint<Client>,
        connection: Connection,
        stream: RecvStream,
        id: u32,
    }

    fn start(world: State) -> SocketAddr {
        let (listener, settings) = both_ports();
        let address = listener.local_addr().unwrap();
        let bombers = crustank_bombers::State::with_map(Map::empty(SIZE), vec![(0, 0)], 1);
        let rooms = vec![Room::of(Game::new(world)), Room::of(Game::new(bombers))];
        thread::spawn(move || runtime::serve(listener, rooms, Some(settings)));
        address
    }

    fn both_ports() -> (TcpListener, Settings) {
        loop {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            if let Ok(settings) = Settings::bind(listener.local_addr().unwrap(), None) {
                return (listener, settings);
            }
        }
    }

    fn empty_world() -> State {
        State::with_map(Map::empty(SIZE), vec![(0, 0), (64, 64)])
    }

    async fn certificate(address: SocketAddr) -> Sha256Digest {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let request =
            format!("GET /certificate HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        assert!(
            answer
                .to_lowercase()
                .contains("access-control-allow-origin: *")
        );
        let hash = answer.lines().last().unwrap();
        let bytes: Vec<u8> = (0..hash.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hash[at..at + 2], 16).unwrap())
            .collect();
        Sha256Digest::new(bytes.try_into().unwrap())
    }

    impl Player {
        async fn join(address: SocketAddr) -> Self {
            Self::come(address, PLAY).await
        }

        async fn come(address: SocketAddr, path: &str) -> Self {
            let config = ClientConfig::builder()
                .with_bind_address("127.0.0.1:0".parse().unwrap())
                .with_server_certificate_hashes([certificate(address).await])
                .build();
            let endpoint = Endpoint::client(config).unwrap();
            let connection = endpoint
                .connect(format!("https://{address}{path}"))
                .await
                .unwrap();
            let stream = connection.accept_uni().await.unwrap();
            let mut player = Self {
                _endpoint: endpoint,
                connection,
                stream,
                id: 0,
            };
            let Kind::Welcome(welcome) = player.reliable().await else {
                panic!("welcome comes first");
            };
            player.id = welcome.id;
            player
        }

        async fn reliable(&mut self) -> Kind {
            timeout(PATIENCE, read(&mut self.stream)).await.unwrap()
        }

        async fn snapshot(&self) -> crustank_protocol::Snapshot {
            let datagram = timeout(PATIENCE, self.connection.receive_datagram())
                .await
                .unwrap()
                .unwrap();
            match ServerMessage::decode(&*datagram).unwrap().kind {
                Some(Kind::Snapshot(snapshot)) => snapshot,
                other => panic!("only snapshots come as datagrams, not {other:?}"),
            }
        }

        fn drive(&self, direction: Direction, sequences: std::ops::RangeInclusive<u32>) {
            let inputs = sequences
                .map(|sequence| Input {
                    direction: Some(direction as i32),
                    fire: false,
                    sequence,
                    seen_tick: 0,
                })
                .collect();
            let message = ClientMessage {
                kind: Some(client_message::Kind::Inputs(Inputs { inputs })),
            };
            self.connection
                .send_datagram(message.encode_to_vec())
                .unwrap();
        }
    }

    async fn read(stream: &mut RecvStream) -> Kind {
        let mut length = [0; 4];
        stream.read_exact(&mut length).await.unwrap();
        let mut message = vec![0; u32::from_be_bytes(length) as usize];
        stream.read_exact(&mut message).await.unwrap();
        ServerMessage::decode(&*message).unwrap().kind.unwrap()
    }

    #[tokio::test]
    async fn path_leads_to_its_game() {
        let address = start(empty_world());

        let tanks = Player::join(address).await;
        let bombers = Player::come(address, "/bombers/wt").await;

        assert!(tanks.snapshot().await.kit.is_none());
        assert!(bombers.snapshot().await.kit.is_some());
        assert_eq!((tanks.id, bombers.id), (1, 1));
    }

    #[tokio::test]
    async fn player_gets_walls_board_and_whole_snapshots() {
        let path = format!("{PLAY}?bot=neural&delay=30");
        let mut player = Player::come(start(empty_world()), &path).await;
        let (mut walls, mut board) = (0, false);
        while walls == 0 || !board {
            match player.reliable().await {
                Kind::Walls(fresh) => walls += fresh.chunks.len(),
                Kind::Leaderboard(leaderboard) => {
                    let own = leaderboard.own.unwrap();
                    assert_eq!((own.pilot(), own.ping_ms), (Pilot::Neural, 30));
                    board = true;
                }
                Kind::Status(_) => {}
                other => panic!("unexpected {other:?}"),
            }
        }

        let first = player.snapshot().await;
        let second = player.snapshot().await;

        assert_eq!(walls, 4);
        assert!(second.tick > first.tick);
        assert_eq!(first.bodies[0].id, player.id);
        assert_eq!(second.bodies, first.bodies);
    }

    #[tokio::test]
    async fn status_counts_open_connections() {
        let address = start(empty_world());
        let mut player = Player::join(address).await;
        let spectator = Player::come(address, WATCH).await;

        wait_for(&mut player, 2).await;
        drop(spectator);

        wait_for(&mut player, 1).await;
    }

    async fn wait_for(player: &mut Player, connections: u32) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            assert!(Instant::now() < deadline);
            if let Kind::Status(status) = player.reliable().await {
                assert_eq!(status.websockets, 0);
                if status.webtransports == connections {
                    return;
                }
            }
        }
    }

    #[tokio::test]
    async fn commands_in_one_message_are_confirmed_and_move_the_tank() {
        let player = Player::join(start(empty_world())).await;
        let before = player.snapshot().await;

        player.drive(Direction::Right, 1..=3);
        player.drive(Direction::Right, 2..=4);

        let deadline = Instant::now() + PATIENCE;
        let after = loop {
            assert!(Instant::now() < deadline);
            let snapshot = player.snapshot().await;
            if snapshot.ack == 4 {
                break snapshot;
            }
        };
        assert!(after.bodies[0].x > before.bodies[0].x);
    }

    #[tokio::test]
    async fn snapshot_too_big_for_a_datagram_comes_in_a_stream() {
        let mut world = empty_world();
        for id in 1000..1300 {
            world.add_tank(id);
        }
        let player = Player::join(start(world)).await;

        let mut stream = timeout(PATIENCE, player.connection.accept_uni())
            .await
            .unwrap()
            .unwrap();

        let Kind::Snapshot(snapshot) = read(&mut stream).await else {
            panic!("a snapshot was expected");
        };
        assert!(snapshot.bodies.len() > 250);
    }

    #[tokio::test]
    async fn player_who_closes_the_page_leaves_the_others() {
        let address = start(empty_world());
        let first = Player::join(address).await;
        let second = Player::join(address).await;
        let id = second.id;
        let sees = |snapshot: &crustank_protocol::Snapshot| {
            snapshot.bodies.iter().any(|tank| tank.id == id)
        };

        let deadline = Instant::now() + PATIENCE;
        while !sees(&first.snapshot().await) {
            assert!(Instant::now() < deadline);
        }
        second
            .connection
            .close(wtransport::VarInt::from_u32(0), b"");

        while sees(&first.snapshot().await) {
            assert!(Instant::now() < deadline);
        }
    }

    async fn can_connect(door: &Door, hash: &str) -> bool {
        let bytes: Vec<u8> = (0..hash.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hash[at..at + 2], 16).unwrap())
            .collect();
        let config = ClientConfig::builder()
            .with_bind_address("127.0.0.1:0".parse().unwrap())
            .with_server_certificate_hashes([Sha256Digest::new(bytes.try_into().unwrap())])
            .build();
        let client = Endpoint::client(config).unwrap();
        let address = door.endpoint.local_addr().unwrap();
        let welcomes = async {
            let request = door.endpoint.accept().await.await.ok()?;
            request.accept().await.ok()
        };
        let connects = client.connect(format!("https://{address}/wt"));
        let (_, connected) = tokio::join!(welcomes, connects);
        connected.is_ok()
    }

    fn anywhere(files: Option<Files>) -> Settings {
        Settings::bind("127.0.0.1:0".parse().unwrap(), files).unwrap()
    }

    #[tokio::test]
    async fn own_certificate_is_replaced_without_a_restart() {
        let mut door = Door::open(anywhere(None)).await.unwrap();
        let trust = door.trust();
        let old = door.fingerprint.clone();
        assert!(can_connect(&door, &old).await);

        door.renew().await.unwrap();

        let new = door.fingerprint.clone();
        assert_ne!(new, old);
        assert_eq!(*trust.borrow(), Trust::ByHash(new.clone()));
        assert!(can_connect(&door, &new).await);
        assert!(!can_connect(&door, &old).await);
    }

    #[tokio::test]
    async fn certificate_from_files_is_taken_again_when_it_changes() {
        let folder = std::env::temp_dir().join(format!("crustank-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let files = Files {
            certificate: folder.join("certificate.pem"),
            key: folder.join("key.pem"),
        };
        let put = async |identity: &Identity| {
            let chain = identity.certificate_chain();
            chain.store_pemfile(&files.certificate).await.unwrap();
            let key = identity.private_key();
            key.store_secret_pemfile(&files.key).await.unwrap();
        };
        let (first, second) = (
            Identity::self_signed(NAMES).unwrap(),
            Identity::self_signed(NAMES).unwrap(),
        );
        put(&first).await;
        let mut door = Door::open(anywhere(Some(files.clone()))).await.unwrap();
        assert_eq!(*door.trust().borrow(), Trust::ByAuthority);
        assert!(can_connect(&door, &fingerprint(&first)).await);

        door.renew().await.unwrap();
        assert_eq!(door.fingerprint, fingerprint(&first));
        put(&second).await;
        door.renew().await.unwrap();

        assert!(can_connect(&door, &fingerprint(&second)).await);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[tokio::test]
    async fn spectator_sees_players_but_is_not_one_of_them() {
        let address = start(empty_world());
        let first = Player::join(address).await;
        let second = Player::join(address).await;
        let spectator = Player::come(address, WATCH).await;
        assert_eq!(spectator.id, 0);

        spectator.drive(Direction::Right, 1..=1);
        let deadline = Instant::now() + PATIENCE;
        let seen = loop {
            assert!(Instant::now() < deadline);
            let snapshot = spectator.snapshot().await;
            if snapshot.bodies.len() == 2 {
                break snapshot;
            }
        };
        let ids = [seen.bodies[0].id, seen.bodies[1].id];
        let later = loop {
            let snapshot = first.snapshot().await;
            if snapshot.tick > seen.tick {
                break snapshot;
            }
        };

        assert!(ids.contains(&first.id) && ids.contains(&second.id));
        assert_eq!(later.bodies.len(), 2);
    }

    #[tokio::test]
    async fn other_paths_are_refused() {
        let address = start(empty_world());
        let config = ClientConfig::builder()
            .with_bind_address("127.0.0.1:0".parse().unwrap())
            .with_server_certificate_hashes([certificate(address).await])
            .build();

        let refused = Endpoint::client(config)
            .unwrap()
            .connect(format!("https://{address}/other"))
            .await;

        assert!(refused.is_err());
    }
}
