use std::{
    collections::HashMap,
    io::{self, Read, Write},
    mem,
    net::{Shutdown, TcpStream},
    os::fd::{AsFd, AsRawFd},
};

use io_uring::{IoUring, cqueue, opcode, squeue, types::Fd};

use crate::{
    buffers::{Buffers, GROUP},
    client::{Client, Gone},
    event_loop::{Door, Shared},
    game::Event,
    stats::Protocol,
    view::World,
};

const REQUESTS: u32 = 4096;
const ANSWERS: u32 = 4 * REQUESTS;

const BELL: u32 = 0;
const RECEIVED: u32 = 1;
const SENT: u32 = 2;

pub fn run(shared: &Shared, door: &Door) {
    let mut worker = Worker::new(shared, door).expect("io_uring needs Linux 6.1 or newer");
    let mut answers = Vec::with_capacity(ANSWERS as usize);
    loop {
        worker.wait(&mut answers);
        for answer in answers.drain(..) {
            worker.handle(&answer);
        }
        shared.hand_over(&mut worker.events);
    }
}

struct Worker<'a> {
    shared: &'a Shared,
    door: &'a Door,
    ring: IoUring,
    buffers: Buffers,
    seats: HashMap<u32, Seat>,
    events: Vec<Event>,
    shown_tick: u64,
}

struct Seat {
    client: Client<Pipe>,
    stream: TcpStream,
    sending: Vec<u8>,
    sent: usize,
    is_sending: bool,
    is_receiving: bool,
    is_leaving: bool,
}

impl<'a> Worker<'a> {
    fn new(shared: &'a Shared, door: &'a Door) -> io::Result<Self> {
        let ring = IoUring::builder()
            .setup_single_issuer()
            .setup_defer_taskrun()
            .setup_cqsize(ANSWERS)
            .build(REQUESTS)?;
        let buffers = Buffers::register(&ring)?;
        let mut worker = Self {
            shared,
            door,
            ring,
            buffers,
            seats: HashMap::new(),
            events: Vec::new(),
            shown_tick: 0,
        };
        worker.listen_for_bell();
        Ok(worker)
    }

    fn wait(&mut self, answers: &mut Vec<cqueue::Entry>) {
        match self.ring.submit_and_wait(1) {
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.raw_os_error(),
                    Some(libc::EINTR | libc::EBUSY | libc::EAGAIN)
                ) => {}
            Err(error) => panic!("io_uring works: {error}"),
        }
        answers.extend(self.ring.completion());
    }

    fn handle(&mut self, answer: &cqueue::Entry) {
        let (kind, id) = parts(answer.user_data());
        match kind {
            BELL => {
                if !cqueue::more(answer.flags()) {
                    self.listen_for_bell();
                }
                self.answer_bell();
            }
            RECEIVED => self.received(id, answer),
            SENT => self.sent(id, answer.result()),
            _ => unreachable!("unknown request"),
        }
    }

    fn answer_bell(&mut self) {
        self.door.bell.silence();

        for stream in self.door.arrivals() {
            let id = self.shared.next_id();
            let mut seat = Seat::new(id, stream);
            seat.receive(id, &mut self.ring);
            self.seats.insert(id, seat);
        }

        let world = self.shared.world();
        if world.tick != self.shown_tick {
            self.shown_tick = world.tick;
            self.show(&world);
        }
    }

    fn show(&mut self, world: &World) {
        let mut gone = Vec::new();
        for (&id, seat) in &mut self.seats {
            if seat.is_sending || seat.is_leaving {
                continue;
            }
            let shown = seat.client.show(world, &self.shared.stats);
            if shown.and_then(|()| seat.send(id, &mut self.ring)).is_err() {
                gone.push(id);
            }
        }
        for id in gone {
            self.leave(id);
        }
    }

    fn received(&mut self, id: u32, answer: &cqueue::Entry) {
        let result = answer.result();
        let buffer = cqueue::buffer_select(answer.flags());
        let Some(seat) = self.seats.get_mut(&id) else {
            return;
        };
        seat.is_receiving = cqueue::more(answer.flags());

        if let Some(buffer) = buffer {
            if let (Ok(length), Some(pipe)) = (usize::try_from(result), seat.client.socket()) {
                let bytes = self.buffers.filled(buffer, length);
                pipe.incoming.extend_from_slice(bytes);
            }
            self.buffers.give_back(buffer);
        }

        let is_closed = result <= 0 && result != -libc::ENOBUFS;
        let served = if is_closed || seat.is_leaving {
            Err(Gone)
        } else {
            let read = seat.client.read(&mut self.events, self.shared);
            read.and_then(|()| seat.send(id, &mut self.ring))
        };
        if served.is_err() {
            self.leave(id);
        } else if !seat.is_receiving {
            seat.receive(id, &mut self.ring);
        }
    }

    fn sent(&mut self, id: u32, result: i32) {
        let Some(seat) = self.seats.get_mut(&id) else {
            return;
        };
        seat.is_sending = false;
        let served = match usize::try_from(result) {
            Ok(count) if count > 0 && !seat.is_leaving => {
                seat.sent += count;
                seat.send(id, &mut self.ring)
            }
            _ => Err(Gone),
        };
        if served.is_err() {
            self.leave(id);
        }
    }

    fn leave(&mut self, id: u32) {
        let Some(seat) = self.seats.get_mut(&id) else {
            return;
        };
        if !seat.is_leaving {
            seat.is_leaving = true;
            let _ = seat.stream.shutdown(Shutdown::Both);
            if seat.client.is_playing() {
                self.events.push(Event::Leave(id));
                self.shared.stats.disconnected(Protocol::WebSocket);
                println!("player {id} disconnected");
            }
        }
        if !seat.is_sending && !seat.is_receiving {
            self.seats.remove(&id);
        }
    }

    fn listen_for_bell(&mut self) {
        let bell = Fd(self.door.bell.as_fd().as_raw_fd());
        let request = opcode::PollAdd::new(bell, libc::POLLIN as u32)
            .multi(true)
            .build()
            .user_data(token(BELL, 0));
        unsafe { push(&mut self.ring, &request) };
    }
}

impl Seat {
    fn new(id: u32, stream: TcpStream) -> Self {
        Self {
            client: Client::new(id, Pipe::default()),
            stream,
            sending: Vec::new(),
            sent: 0,
            is_sending: false,
            is_receiving: false,
            is_leaving: false,
        }
    }

    fn receive(&mut self, id: u32, ring: &mut IoUring) {
        let request = opcode::RecvMulti::new(Fd(self.stream.as_raw_fd()), GROUP)
            .build()
            .user_data(token(RECEIVED, id));
        unsafe { push(ring, &request) };
        self.is_receiving = true;
    }

    fn send(&mut self, id: u32, ring: &mut IoUring) -> Result<(), Gone> {
        if self.is_sending {
            return Ok(());
        }
        if self.sent == self.sending.len() {
            self.client.flush()?;
            self.sending.clear();
            self.sent = 0;
            if let Some(pipe) = self.client.socket() {
                mem::swap(&mut self.sending, &mut pipe.outgoing);
            }
        }
        let rest = &self.sending[self.sent..];
        if rest.is_empty() {
            return Ok(());
        }
        let length = u32::try_from(rest.len()).map_err(|_| Gone)?;
        let request = opcode::Send::new(Fd(self.stream.as_raw_fd()), rest.as_ptr(), length)
            .flags(libc::MSG_NOSIGNAL)
            .build()
            .user_data(token(SENT, id));
        unsafe { push(ring, &request) };
        self.is_sending = true;
        Ok(())
    }
}

unsafe fn push(ring: &mut IoUring, request: &squeue::Entry) {
    while unsafe { ring.submission().push(request) }.is_err() {
        ring.submit().expect("io_uring accepts requests");
    }
}

fn token(kind: u32, id: u32) -> u64 {
    u64::from(kind) << 32 | u64::from(id)
}

fn parts(token: u64) -> (u32, u32) {
    ((token >> 32) as u32, token as u32)
}

#[derive(Default)]
struct Pipe {
    incoming: Vec<u8>,
    taken: usize,
    outgoing: Vec<u8>,
}

impl Read for Pipe {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = &self.incoming[self.taken..];
        if left.is_empty() {
            self.incoming.clear();
            self.taken = 0;
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let count = left.len().min(buffer.len());
        buffer[..count].copy_from_slice(&left[..count]);
        self.taken += count;
        Ok(count)
    }
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.outgoing.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_carries_kind_and_player() {
        assert_eq!(parts(token(SENT, u32::MAX)), (SENT, u32::MAX));
        assert_eq!(parts(token(BELL, 0)), (BELL, 0));
    }

    #[test]
    fn pipe_gives_what_came_and_then_waits() {
        let mut pipe = Pipe::default();
        pipe.incoming.extend_from_slice(b"hello");
        let mut buffer = [0; 3];

        assert_eq!(pipe.read(&mut buffer).unwrap(), 3);
        assert_eq!(pipe.read(&mut buffer).unwrap(), 2);
        let error = pipe.read(&mut buffer).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(pipe.incoming.is_empty());
    }
}
