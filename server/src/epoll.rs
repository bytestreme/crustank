use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::TcpStream,
    os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    ptr,
};

use crate::{
    client::{Client, Gone},
    event_loop::{Door, Shared},
    game::Event,
    stats::Protocol,
    view::World,
};

const BELL: u64 = 0;
const READY_BATCH: usize = 1024;

pub fn run(shared: &Shared, door: &Door) {
    let mut worker = Worker::new(shared, door);
    let mut ready = Vec::with_capacity(READY_BATCH);
    loop {
        worker.epoll.wait(&mut ready).expect("epoll works");
        for event in &ready {
            match event.u64 {
                BELL => worker.answer_bell(),
                id => worker.serve(id as u32, event.events & libc::EPOLLOUT as u32 != 0),
            }
        }
        shared.hand_over(&mut worker.events);
    }
}

struct Worker<'a> {
    shared: &'a Shared,
    door: &'a Door,
    epoll: Epoll,
    seats: HashMap<u32, Seat>,
    events: Vec<Event>,
    shown_tick: u64,
}

struct Seat {
    client: Client<Socket>,
    blocked: bool,
}

impl<'a> Worker<'a> {
    fn new(shared: &'a Shared, door: &'a Door) -> Self {
        let epoll = Epoll::new().expect("epoll is available");
        epoll
            .add(&door.bell, BELL, Interest::Read)
            .expect("bell can be watched");
        Self {
            shared,
            door,
            epoll,
            seats: HashMap::new(),
            events: Vec::new(),
            shown_tick: 0,
        }
    }

    fn answer_bell(&mut self) {
        self.door.bell.silence();

        for stream in self.door.arrivals() {
            let id = self.shared.next_id();
            if stream.set_nonblocking(true).is_ok()
                && self
                    .epoll
                    .add(&stream, u64::from(id), Interest::Read)
                    .is_ok()
            {
                let client = Client::new(id, Socket::new(stream));
                self.seats.insert(
                    id,
                    Seat {
                        client,
                        blocked: false,
                    },
                );
                self.serve(id, false);
            }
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
            if seat.blocked {
                continue;
            }
            let shown = seat.client.show(world, &self.shared.stats);
            if shown.and_then(|()| seat.flush(id, &self.epoll)).is_err() {
                gone.push(id);
            }
        }
        for id in gone {
            self.forget(id);
        }
    }

    fn serve(&mut self, id: u32, writable: bool) {
        let Some(seat) = self.seats.get_mut(&id) else {
            return;
        };
        if let Some(socket) = seat.client.socket() {
            socket.drained = false;
        }
        let served = seat.client.read(&mut self.events, self.shared);
        let served = served.and_then(|()| {
            if writable || !seat.blocked {
                seat.flush(id, &self.epoll)
            } else {
                Ok(())
            }
        });
        if served.is_err() {
            self.forget(id);
        }
    }

    fn forget(&mut self, id: u32) {
        if let Some(seat) = self.seats.remove(&id)
            && seat.client.is_playing()
        {
            self.events.push(Event::Leave(id));
            self.shared.stats.disconnected(Protocol::WebSocket);
            println!("player {id} disconnected");
        }
    }
}

impl Seat {
    fn flush(&mut self, id: u32, epoll: &Epoll) -> Result<(), Gone> {
        let blocked = !self.client.flush()?;
        if blocked != self.blocked {
            self.blocked = blocked;
            let interest = if blocked {
                Interest::ReadAndWrite
            } else {
                Interest::Read
            };
            let socket = self.client.socket().ok_or(Gone)?;
            epoll
                .change(&*socket, u64::from(id), interest)
                .map_err(|_| Gone)?;
        }
        Ok(())
    }
}

struct Socket {
    stream: TcpStream,
    drained: bool,
}

impl Socket {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            drained: false,
        }
    }
}

impl Read for Socket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.drained {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let count = self.stream.read(buffer)?;
        self.drained = count > 0 && count < buffer.len();
        Ok(count)
    }
}

impl Write for Socket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

impl AsFd for Socket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

type Ready = libc::epoll_event;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Interest {
    Read,
    ReadAndWrite,
}

struct Epoll(OwnedFd);

impl Epoll {
    fn new() -> io::Result<Self> {
        let fd = check(unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) })?;
        Ok(Self(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn add(&self, source: impl AsFd, token: u64, interest: Interest) -> io::Result<()> {
        self.control(libc::EPOLL_CTL_ADD, source.as_fd(), token, interest)
    }

    fn change(&self, source: impl AsFd, token: u64, interest: Interest) -> io::Result<()> {
        self.control(libc::EPOLL_CTL_MOD, source.as_fd(), token, interest)
    }

    fn wait(&self, ready: &mut Vec<Ready>) -> io::Result<()> {
        ready.clear();
        let room = ready.capacity() as i32;
        let count = loop {
            let result =
                unsafe { libc::epoll_wait(self.0.as_raw_fd(), ready.as_mut_ptr(), room, -1) };
            match check(result) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => break result?,
            }
        };
        unsafe { ready.set_len(count as usize) };
        Ok(())
    }

    fn control(
        &self,
        operation: i32,
        source: BorrowedFd,
        token: u64,
        interest: Interest,
    ) -> io::Result<()> {
        let events = match interest {
            Interest::Read => libc::EPOLLIN,
            Interest::ReadAndWrite => libc::EPOLLIN | libc::EPOLLOUT,
        };
        let mut event = libc::epoll_event {
            events: events as u32,
            u64: token,
        };
        let event = ptr::from_mut(&mut event);
        check(unsafe {
            libc::epoll_ctl(self.0.as_raw_fd(), operation, source.as_raw_fd(), event)
        })?;
        Ok(())
    }
}

fn check(result: i32) -> io::Result<i32> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;
    use crate::bell::Bell;

    fn tokens(epoll: &Epoll) -> Vec<u64> {
        let mut ready = Vec::with_capacity(8);
        epoll.wait(&mut ready).unwrap();
        ready.iter().map(|event| event.u64).collect()
    }

    #[test]
    fn bell_rings_until_it_is_silenced() {
        let (epoll, bell, other) = (
            Epoll::new().unwrap(),
            Bell::new().unwrap(),
            Bell::new().unwrap(),
        );
        epoll.add(&bell, 7, Interest::Read).unwrap();
        epoll.add(&other, 8, Interest::Read).unwrap();

        bell.ring();
        bell.ring();

        assert_eq!(tokens(&epoll), [7]);
        assert_eq!(tokens(&epoll), [7]);
        bell.silence();
        other.ring();
        assert_eq!(tokens(&epoll), [8]);
    }

    #[test]
    fn socket_reports_room_for_writing_only_when_asked() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (epoll, bell) = (Epoll::new().unwrap(), Bell::new().unwrap());
        epoll.add(&socket, 1, Interest::Read).unwrap();
        epoll.add(&bell, 2, Interest::Read).unwrap();
        bell.ring();

        assert_eq!(tokens(&epoll), [2]);

        bell.silence();
        epoll.change(&socket, 1, Interest::ReadAndWrite).unwrap();
        assert_eq!(tokens(&epoll), [1]);
    }
}
