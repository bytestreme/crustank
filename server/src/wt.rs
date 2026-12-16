use std::{
    error::Error,
    io,
    net::{SocketAddr, UdpSocket},
    sync::Arc,
    time::Duration,
};

use axum::body::Bytes;
use socket2::SockRef;
use tokio::{sync::mpsc, task::JoinHandle};
use wtransport::{
    Connection, Endpoint, Identity, SendStream, ServerConfig,
    config::QuicTransportConfig,
    endpoint::{IncomingSession, endpoint_side::Server},
    error::SendDatagramError,
};

use crate::{game::Event, runtime::Shared, view::Viewer, wire};

const PATH: &str = "/wt";
const NAMES: [&str; 2] = ["localhost", "127.0.0.1"];
const SOCKET_BUFFER: usize = 4 * 1024 * 1024;
const WAITING_DATAGRAMS: usize = 8 * 1024;
const WAITING_MESSAGES: usize = 4;
const KEEP_ALIVE: Duration = Duration::from_secs(3);
const SILENCE: Duration = Duration::from_secs(10);

pub struct Door {
    pub certificate: String,
    endpoint: Endpoint<Server>,
}

impl Door {
    pub fn open(address: SocketAddr) -> Result<Self, Box<dyn Error>> {
        let identity = Identity::self_signed(NAMES)?;
        let hash = identity.certificate_chain().as_slice()[0].hash();
        let certificate = hash.as_ref().iter().map(|byte| format!("{byte:02x}"));

        let mut transport = QuicTransportConfig::default();
        transport
            .datagram_send_buffer_size(WAITING_DATAGRAMS)
            .keep_alive_interval(Some(KEEP_ALIVE))
            .max_idle_timeout(Some(SILENCE.try_into()?));
        let config = ServerConfig::builder()
            .with_bind_socket(roomy_socket(address)?)
            .with_custom_transport(identity.clone_identity(), transport)
            .build();
        Ok(Self {
            certificate: certificate.collect(),
            endpoint: Endpoint::server(config)?,
        })
    }

    pub async fn accept(self, shared: Arc<Shared>) {
        loop {
            let session = self.endpoint.accept().await;
            tokio::spawn(greet(session, Arc::clone(&shared)));
        }
    }
}

fn roomy_socket(address: SocketAddr) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind(address)?;
    let options = SockRef::from(&socket);
    let _ = options.set_recv_buffer_size(SOCKET_BUFFER);
    let _ = options.set_send_buffer_size(SOCKET_BUFFER);
    Ok(socket)
}

async fn greet(session: IncomingSession, shared: Arc<Shared>) {
    let Ok(request) = session.await else {
        return;
    };
    if request.path() != PATH {
        request.not_found().await;
        return;
    }
    let Ok(connection) = request.accept().await else {
        return;
    };
    let Ok(stream) = open_stream(&connection).await else {
        return;
    };

    let id = shared.next_id();
    let (reliable, messages) = mpsc::channel(WAITING_MESSAGES);
    tokio::spawn(write_all(stream, messages));
    let welcome = wire::welcome(id, shared.field_tiles);
    if reliable.send(welcome).await.is_err() {
        return;
    }
    shared.join(id).await;
    play(id, connection, reliable, &shared).await;
    shared.leave(id).await;
}

async fn play(id: u32, connection: Connection, reliable: mpsc::Sender<Bytes>, shared: &Shared) {
    let connection = Arc::new(connection);
    let mut worlds = shared.worlds.subscribe();
    let mut viewer = Viewer::new(id);
    let mut large: Option<JoinHandle<()>> = None;

    loop {
        tokio::select! {
            datagram = connection.receive_datagram() => {
                let Ok(datagram) = datagram else {
                    break;
                };
                for command in wire::inputs(&datagram) {
                    let _ = shared.events.send(Event::Input(id, command)).await;
                }
            }
            changed = worlds.changed() => {
                if changed.is_err() {
                    break;
                }
                let world = Arc::clone(&worlds.borrow_and_update());

                if let Some(snapshot) = viewer.snapshot(&world) {
                    shared.stats.sent(snapshot.len());
                    match connection.send_datagram(&snapshot) {
                        Ok(()) => {}
                        Err(SendDatagramError::TooLarge) => {
                            if large.as_ref().is_none_or(JoinHandle::is_finished) {
                                let connection = Arc::clone(&connection);
                                large = Some(tokio::spawn(send_alone(connection, snapshot)));
                            }
                        }
                        Err(_) => break,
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

    use crustank_core::{Map, State};
    use crustank_protocol::{
        ClientMessage, Direction, Input, Inputs, ServerMessage, client_message,
        server_message::Kind,
    };
    use prost::Message as _;
    use tokio::time::{Instant, timeout};
    use wtransport::{
        ClientConfig, RecvStream, endpoint::endpoint_side::Client, tls::Sha256Digest,
    };

    use super::*;
    use crate::{game::Game, runtime};

    const SIZE: i32 = 64;
    const PATIENCE: Duration = Duration::from_secs(5);

    struct Player {
        _endpoint: Endpoint<Client>,
        connection: Connection,
        stream: RecvStream,
        id: u32,
    }

    fn start(world: State) -> SocketAddr {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || runtime::serve(listener, Game::new(world), SIZE as u32));
        address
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
            let config = ClientConfig::builder()
                .with_bind_default()
                .with_server_certificate_hashes([certificate(address).await])
                .build();
            let endpoint = Endpoint::client(config).unwrap();
            let connection = endpoint
                .connect(format!("https://{address}/wt"))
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
    async fn player_gets_walls_board_and_whole_snapshots() {
        let mut player = Player::join(start(empty_world())).await;
        let (mut walls, mut board) = (0, false);
        while walls == 0 || !board {
            match player.reliable().await {
                Kind::Walls(fresh) => walls += fresh.chunks.len(),
                Kind::Leaderboard(_) => board = true,
                other => panic!("unexpected {other:?}"),
            }
        }

        let first = player.snapshot().await;
        let second = player.snapshot().await;

        assert_eq!(walls, 4);
        assert!(second.tick > first.tick);
        assert_eq!(first.tanks[0].id, player.id);
        assert_eq!(second.tanks, first.tanks);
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
        assert!(after.tanks[0].x > before.tanks[0].x);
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
        assert!(snapshot.tanks.len() > 250);
    }

    #[tokio::test]
    async fn player_who_closes_the_page_leaves_the_others() {
        let address = start(empty_world());
        let first = Player::join(address).await;
        let second = Player::join(address).await;
        let id = second.id;
        let sees = |snapshot: &crustank_protocol::Snapshot| {
            snapshot.tanks.iter().any(|tank| tank.id == id)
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

    #[tokio::test]
    async fn other_paths_are_refused() {
        let address = start(empty_world());
        let config = ClientConfig::builder()
            .with_bind_default()
            .with_server_certificate_hashes([certificate(address).await])
            .build();

        let refused = Endpoint::client(config)
            .unwrap()
            .connect(format!("https://{address}/other"))
            .await;

        assert!(refused.is_err());
    }
}
