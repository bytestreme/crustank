use std::{
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Duration,
};

pub const REPORT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Stats {
    clients: AtomicU64,
    bytes: AtomicU64,
    messages: AtomicU64,
}

impl Stats {
    pub fn connected(&self) {
        self.clients.fetch_add(1, Relaxed);
    }

    pub fn disconnected(&self) {
        self.clients.fetch_sub(1, Relaxed);
    }

    pub fn sent(&self, bytes: usize) {
        self.bytes.fetch_add(bytes as u64, Relaxed);
        self.messages.fetch_add(1, Relaxed);
    }

    pub fn report(&self) {
        let bytes = self.bytes.swap(0, Relaxed);
        let messages = self.messages.swap(0, Relaxed);
        let clients = self.clients.load(Relaxed);
        if let (Some(bytes), Some(messages)) =
            (bytes.checked_div(clients), messages.checked_div(clients))
        {
            println!(
                "net: {clients} clients, {} B/s and {} msg/s per client",
                bytes / REPORT.as_secs(),
                messages / REPORT.as_secs(),
            );
        }
    }
}
