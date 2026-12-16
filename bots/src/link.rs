use std::{
    collections::VecDeque,
    error::Error,
    io,
    net::{Ipv4Addr, UdpSocket},
    sync::Arc,
};

use crustank_protocol::{
    ClientMessage, Input, Inputs, ServerMessage, client_message, server_message::Kind,
};
use futures_util::{SinkExt, StreamExt};
use prost::Message as _;
use socket2::SockRef;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::mpsc,
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};
use wtransport::{
    ClientConfig, Connection, Endpoint, RecvStream, endpoint::endpoint_side::Client,
    tls::Sha256Digest,
};

const READ_BUFFER: usize = 4096;
const WAITING_MESSAGES: usize = 16;
const REPEATED_INPUTS: usize = 16;
const SOCKETS: usize = 16;
const SOCKET_BUFFER: usize = 4 * 1024 * 1024;

type Failure = Box<dyn Error + Send + Sync>;

pub enum Network {
    WebSocket {
        url: String,
    },
    WebTransport {
        url: String,
        sockets: Vec<Endpoint<Client>>,
    },
}

pub enum Link {
    WebSocket(Box<WebSocketStream<MaybeTlsStream<TcpStream>>>),
    WebTransport {
        connection: Arc<Connection>,
        reliable: mpsc::Receiver<ServerMessage>,
        unconfirmed: VecDeque<Input>,
    },
}

impl Network {
    pub async fn new(url: String) -> Result<Self, Failure> {
        if !url.starts_with("https://") {
            return Ok(Self::WebSocket { url });
        }
        let certificate = certificate(&url).await?;
        let sockets = (0..SOCKETS).map(|_| {
            let config = ClientConfig::builder()
                .with_bind_socket(roomy_socket()?)
                .with_server_certificate_hashes([certificate.clone()])
                .build();
            Endpoint::client(config)
        });
        Ok(Self::WebTransport {
            sockets: sockets.collect::<io::Result<_>>()?,
            url,
        })
    }

    pub async fn connect(&self, number: usize, introduction: &str) -> Result<Link, Failure> {
        match self {
            Self::WebSocket { url } => {
                let config = WebSocketConfig::default().read_buffer_size(READ_BUFFER);
                let url = format!("{url}?{introduction}");
                let (socket, _) = connect_async_with_config(url, Some(config), true).await?;
                Ok(Link::WebSocket(Box::new(socket)))
            }
            Self::WebTransport { url, sockets } => {
                let socket = &sockets[number % sockets.len()];
                let url = format!("{url}?{introduction}");
                let connection = Arc::new(socket.connect(url).await?);
                let (messages, reliable) = mpsc::channel(WAITING_MESSAGES);
                tokio::spawn(accept_streams(Arc::clone(&connection), messages));
                Ok(Link::WebTransport {
                    connection,
                    reliable,
                    unconfirmed: VecDeque::new(),
                })
            }
        }
    }
}

impl Link {
    pub async fn receive(&mut self) -> Option<(ServerMessage, usize)> {
        match self {
            Self::WebSocket(socket) => loop {
                if let Message::Binary(bytes) = socket.next().await?.ok()? {
                    let size = bytes.len();
                    return Some((ServerMessage::decode(bytes).ok()?, size));
                }
            },
            Self::WebTransport {
                connection,
                reliable,
                unconfirmed,
            } => {
                let (message, size) = tokio::select! {
                    datagram = connection.receive_datagram() => {
                        let datagram = datagram.ok()?;
                        (ServerMessage::decode(&*datagram).ok()?, datagram.len())
                    }
                    message = reliable.recv() => {
                        let message = message?;
                        let size = message.encoded_len();
                        (message, size)
                    }
                };
                if let Some(Kind::Snapshot(snapshot)) = &message.kind {
                    unconfirmed.retain(|input| input.sequence > snapshot.ack);
                }
                Some((message, size))
            }
        }
    }

    pub async fn send(&mut self, input: Input) -> bool {
        match self {
            Self::WebSocket(socket) => {
                let bytes = encode(client_message::Kind::Input(input));
                socket.send(Message::Binary(bytes.into())).await.is_ok()
            }
            Self::WebTransport {
                connection,
                unconfirmed,
                ..
            } => {
                if unconfirmed.len() == REPEATED_INPUTS {
                    unconfirmed.pop_front();
                }
                unconfirmed.push_back(input);
                let inputs = unconfirmed.iter().copied().collect();
                let bytes = encode(client_message::Kind::Inputs(Inputs { inputs }));
                connection.send_datagram(bytes).is_ok()
            }
        }
    }
}

fn roomy_socket() -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    let options = SockRef::from(&socket);
    let _ = options.set_recv_buffer_size(SOCKET_BUFFER);
    let _ = options.set_send_buffer_size(SOCKET_BUFFER);
    Ok(socket)
}

fn encode(kind: client_message::Kind) -> Vec<u8> {
    ClientMessage { kind: Some(kind) }.encode_to_vec()
}

async fn accept_streams(connection: Arc<Connection>, messages: mpsc::Sender<ServerMessage>) {
    while let Ok(stream) = connection.accept_uni().await {
        tokio::spawn(read_stream(stream, messages.clone()));
    }
}

async fn read_stream(mut stream: RecvStream, messages: mpsc::Sender<ServerMessage>) {
    let mut length = [0; 4];
    while stream.read_exact(&mut length).await.is_ok() {
        let mut bytes = vec![0; u32::from_be_bytes(length) as usize];
        if stream.read_exact(&mut bytes).await.is_err() {
            break;
        }
        let Ok(message) = ServerMessage::decode(&*bytes) else {
            break;
        };
        if messages.send(message).await.is_err() {
            break;
        }
    }
}

async fn certificate(url: &str) -> Result<Sha256Digest, Failure> {
    let host = url
        .trim_start_matches("https://")
        .split('/')
        .next()
        .unwrap_or_default();
    let mut stream = TcpStream::connect(host).await?;
    let request = format!("GET /certificate HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    let hash = answer.lines().last().unwrap_or_default();
    digest(hash).ok_or_else(|| "the server does not offer WebTransport".into())
}

fn digest(hash: &str) -> Option<Sha256Digest> {
    let bytes: Option<Vec<u8>> = (0..hash.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hash.get(at..at + 2)?, 16).ok())
        .collect();
    Some(Sha256Digest::new(bytes?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_is_read_from_hex() {
        let digest = digest(&"0f".repeat(32)).unwrap();

        assert_eq!(digest.as_ref(), &[15; 32]);
    }

    #[test]
    fn wrong_digest_is_refused() {
        assert!(digest("").is_none());
        assert!(digest("0f").is_none());
        assert!(digest(&"zz".repeat(32)).is_none());
    }
}
