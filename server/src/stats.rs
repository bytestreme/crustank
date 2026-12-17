use std::{
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};

pub const REPORT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    WebSocket,
    WebTransport,
}

#[derive(Default)]
pub struct Stats {
    websockets: AtomicU64,
    webtransports: AtomicU64,
    bytes: AtomicU64,
    messages: AtomicU64,
}

impl Stats {
    pub fn connected(&self, protocol: Protocol) {
        self.connections(protocol).fetch_add(1, Relaxed);
    }

    pub fn disconnected(&self, protocol: Protocol) {
        self.connections(protocol).fetch_sub(1, Relaxed);
    }

    pub fn open(&self, protocol: Protocol) -> u64 {
        self.connections(protocol).load(Relaxed)
    }

    fn connections(&self, protocol: Protocol) -> &AtomicU64 {
        match protocol {
            Protocol::WebSocket => &self.websockets,
            Protocol::WebTransport => &self.webtransports,
        }
    }

    pub fn sent(&self, bytes: usize) {
        self.bytes.fetch_add(bytes as u64, Relaxed);
        self.messages.fetch_add(1, Relaxed);
    }

    pub fn report(&self, game: &str) {
        let bytes = self.bytes.swap(0, Relaxed);
        let messages = self.messages.swap(0, Relaxed);
        let clients = self.open(Protocol::WebSocket) + self.open(Protocol::WebTransport);
        if let (Some(bytes), Some(messages)) =
            (bytes.checked_div(clients), messages.checked_div(clients))
        {
            println!(
                "net: {game}, {clients} clients, {} B/s and {} msg/s per client",
                bytes / REPORT.as_secs(),
                messages / REPORT.as_secs(),
            );
        }
    }
}
