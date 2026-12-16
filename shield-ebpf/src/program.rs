use core::panic::PanicInfo;

use aya_ebpf::{
    Global,
    bindings::xdp_action::{XDP_DROP, XDP_PASS},
    helpers::bpf_ktime_get_ns,
    macros::{map, xdp},
    maps::{LruHashMap, PerCpuArray},
    programs::XdpContext,
};

use crate::{
    packet::{Frame, sender_to},
    sender::Sender,
};

const REMEMBERED: u32 = 65_536;
const PASSED: u32 = 0;
const DROPPED: u32 = 1;

#[unsafe(no_mangle)]
static PORT: Global<u16> = Global::new(3000);
#[unsafe(no_mangle)]
static LIMIT: Global<u64> = Global::new(0);

#[map]
static SENDERS: LruHashMap<u32, Sender> = LruHashMap::with_max_entries(REMEMBERED, 0);
#[map]
static VERDICTS: PerCpuArray<u64> = PerCpuArray::with_max_entries(2, 0);

#[unsafe(link_section = "license")]
#[unsafe(no_mangle)]
static LICENSE: [u8; 13] = *b"Dual MIT/GPL\0";

#[xdp]
pub fn shield(context: XdpContext) -> u32 {
    let Some(address) = sender_to(PORT.load(), &Packet(&context)) else {
        return XDP_PASS;
    };
    let is_welcome = admit(address);
    if let Some(count) = VERDICTS.get_ptr_mut(if is_welcome { PASSED } else { DROPPED }) {
        unsafe { *count += 1 };
    }
    if is_welcome { XDP_PASS } else { XDP_DROP }
}

#[inline(always)]
fn admit(address: u32) -> bool {
    let now = unsafe { bpf_ktime_get_ns() };
    if let Some(sender) = SENDERS.get_ptr_mut(&address) {
        return unsafe { (*sender).admit(now, LIMIT.load()) };
    }
    let mut sender = Sender::default();
    let is_welcome = sender.admit(now, LIMIT.load());
    let _ = SENDERS.insert(&address, &sender, 0);
    is_welcome
}

struct Packet<'a>(&'a XdpContext);

impl Frame for Packet<'_> {
    #[inline(always)]
    fn read<const N: usize>(&self, at: usize) -> Option<[u8; N]> {
        let start = self.0.data() + at;
        if start + N > self.0.data_end() {
            return None;
        }
        Some(unsafe { *(start as *const [u8; N]) })
    }
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    loop {}
}
