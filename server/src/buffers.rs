use std::{
    alloc::{Layout, alloc_zeroed, dealloc, handle_alloc_error},
    io,
    ptr::NonNull,
    slice,
    sync::atomic::{AtomicU16, Ordering},
};

use io_uring::{IoUring, types::BufRingEntry};

pub const GROUP: u16 = 0;

const COUNT: u16 = 2048;
const SIZE: usize = 512;
const PAGE: usize = 4096;

pub struct Buffers {
    entries: NonNull<BufRingEntry>,
    bytes: NonNull<u8>,
    tail: u16,
}

impl Buffers {
    pub fn register(ring: &IoUring) -> io::Result<Self> {
        let mut buffers = Self {
            entries: allocate(entries_layout()).cast(),
            bytes: allocate(bytes_layout()),
            tail: 0,
        };
        let address = buffers.entries.as_ptr() as u64;
        unsafe {
            ring.submitter()
                .register_buf_ring_with_flags(address, COUNT, GROUP, 0)?;
        }
        for id in 0..COUNT {
            buffers.give_back(id);
        }
        Ok(buffers)
    }

    pub fn filled(&self, id: u16, length: usize) -> &[u8] {
        assert!(id < COUNT && length <= SIZE);
        unsafe { slice::from_raw_parts(self.bytes.as_ptr().add(usize::from(id) * SIZE), length) }
    }

    pub fn give_back(&mut self, id: u16) {
        assert!(id < COUNT);
        let place = usize::from(self.tail % COUNT);
        self.tail = self.tail.wrapping_add(1);
        unsafe {
            let entry = &mut *self.entries.as_ptr().add(place);
            entry.set_addr(self.bytes.as_ptr().add(usize::from(id) * SIZE) as u64);
            entry.set_len(SIZE as u32);
            entry.set_bid(id);
            let tail = BufRingEntry::tail(self.entries.as_ptr()).cast::<AtomicU16>();
            (*tail).store(self.tail, Ordering::Release);
        }
    }
}

impl Drop for Buffers {
    fn drop(&mut self) {
        unsafe {
            dealloc(self.entries.as_ptr().cast(), entries_layout());
            dealloc(self.bytes.as_ptr(), bytes_layout());
        }
    }
}

fn allocate(layout: Layout) -> NonNull<u8> {
    NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap_or_else(|| handle_alloc_error(layout))
}

fn entries_layout() -> Layout {
    let size = usize::from(COUNT) * size_of::<BufRingEntry>();
    Layout::from_size_align(size, PAGE).expect("layout is valid")
}

fn bytes_layout() -> Layout {
    Layout::from_size_align(usize::from(COUNT) * SIZE, PAGE).expect("layout is valid")
}
