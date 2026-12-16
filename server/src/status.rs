use std::{
    collections::VecDeque,
    env, fs,
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

use crustank_protocol::{Machine, Shield, Status};

use crate::{
    stats::{Protocol, Stats},
    view::World,
};

const STALE: Duration = Duration::from_secs(5);
const KB_IN_MB: u64 = 1024;
const PACE_WINDOW: Duration = Duration::from_secs(5);

pub struct Reporter {
    shield: Option<PathBuf>,
    before: Option<Counters>,
    pace: Pace,
}

#[derive(Default)]
struct Pace {
    marks: VecDeque<(Instant, u64)>,
}

struct Counters {
    at: Instant,
    cpu: Cpu,
    network: Network,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cpu {
    busy: u64,
    total: u64,
    cores: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Network {
    received: u64,
    sent: u64,
}

impl Reporter {
    pub fn new() -> Self {
        Self {
            shield: env::var_os("SHIELD").map(PathBuf::from),
            before: None,
            pace: Pace::default(),
        }
    }

    pub fn status(&mut self, world: &World, spectators: usize, stats: &Stats) -> Status {
        Status {
            tick_micros: world.tick_time.as_micros() as u32,
            players: world.ranking.places.len() as u32,
            spectators: spectators as u32,
            machine: self.machine(),
            shield: self.shield(),
            websockets: stats.open(Protocol::WebSocket) as u32,
            webtransports: stats.open(Protocol::WebTransport) as u32,
            ticks_per_second: self.pace.per_second(Instant::now(), world.tick),
        }
    }

    fn machine(&mut self) -> Option<Machine> {
        let now = Counters {
            at: Instant::now(),
            cpu: cpu(&fs::read_to_string("/proc/stat").ok()?)?,
            network: network(&fs::read_to_string("/proc/net/dev").ok()?),
        };
        let (memory_used_mb, memory_mb) = memory(&fs::read_to_string("/proc/meminfo").ok()?)?;
        let (disk_used_mb, disk_mb) = disk().unwrap_or_default();
        let before = self.before.replace(now)?;
        let now = self.before.as_ref()?;

        let seconds = (now.at - before.at).as_secs_f64().max(0.001);
        let speed = |now: u64, before: u64| (now.saturating_sub(before) as f64 / seconds) as u32;
        let passed = now.cpu.total.saturating_sub(before.cpu.total).max(1);
        Some(Machine {
            cpu_percent: (now.cpu.busy.saturating_sub(before.cpu.busy) * 100 / passed) as u32,
            cores: now.cpu.cores,
            memory_used_mb,
            memory_mb,
            disk_used_mb,
            disk_mb,
            received_bytes: speed(now.network.received, before.network.received),
            sent_bytes: speed(now.network.sent, before.network.sent),
        })
    }

    fn shield(&self) -> Option<Shield> {
        let path = self.shield.as_ref()?;
        let written = fs::metadata(path).ok()?.modified().ok()?;
        if SystemTime::now().duration_since(written).ok()? > STALE {
            return None;
        }
        shield(&fs::read_to_string(path).ok()?)
    }
}

impl Pace {
    fn per_second(&mut self, now: Instant, tick: u64) -> u32 {
        self.marks.push_back((now, tick));
        while let Some(&(at, _)) = self.marks.get(1)
            && now - at >= PACE_WINDOW
        {
            self.marks.pop_front();
        }
        let (at, before) = self.marks[0];
        let seconds = (now - at).as_secs_f64();
        if seconds == 0.0 {
            return 0;
        }
        (tick.saturating_sub(before) as f64 / seconds).round() as u32
    }
}

fn cpu(stat: &str) -> Option<Cpu> {
    let mut lines = stat.lines();
    let times: Vec<u64> = lines
        .next()?
        .strip_prefix("cpu ")?
        .split_whitespace()
        .take(8)
        .filter_map(|time| time.parse().ok())
        .collect();
    let &[
        user,
        nice,
        system,
        idle,
        waiting,
        interrupts,
        softirq,
        stolen,
    ] = times.as_slice()
    else {
        return None;
    };
    let busy = user + nice + system + interrupts + softirq + stolen;
    Some(Cpu {
        busy,
        total: busy + idle + waiting,
        cores: lines.take_while(|line| line.starts_with("cpu")).count() as u32,
    })
}

fn memory(meminfo: &str) -> Option<(u32, u32)> {
    let field = |name: &str| -> Option<u64> {
        let line = meminfo.lines().find(|line| line.starts_with(name))?;
        line.split_whitespace().nth(1)?.parse().ok()
    };
    let total = field("MemTotal:")?;
    let used = total.saturating_sub(field("MemAvailable:")?);
    Some(((used / KB_IN_MB) as u32, (total / KB_IN_MB) as u32))
}

fn network(dev: &str) -> Network {
    let mut all = Network {
        received: 0,
        sent: 0,
    };
    for (name, counters) in dev.lines().filter_map(|line| line.split_once(':')) {
        if name.trim() == "lo" {
            continue;
        }
        let counters: Vec<u64> = counters
            .split_whitespace()
            .filter_map(|counter| counter.parse().ok())
            .collect();
        all.received += counters.first().copied().unwrap_or(0);
        all.sent += counters.get(8).copied().unwrap_or(0);
    }
    all
}

#[cfg(target_os = "linux")]
fn disk() -> Option<(u32, u32)> {
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(c"/".as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    let stats = unsafe { stats.assume_init() };
    let megabytes = |blocks: u64| (blocks * stats.f_frsize / KB_IN_MB / KB_IN_MB) as u32;
    let used = stats.f_blocks - stats.f_bfree;
    Some((megabytes(used), megabytes(stats.f_blocks)))
}

#[cfg(not(target_os = "linux"))]
fn disk() -> Option<(u32, u32)> {
    None
}

fn shield(state: &str) -> Option<Shield> {
    let numbers: Vec<u64> = state
        .split_whitespace()
        .map(|number| number.parse().ok())
        .collect::<Option<_>>()?;
    let &[passed, dropped, dropped_total, addresses, nanos] = numbers.as_slice() else {
        return None;
    };
    Some(Shield {
        passed: passed as u32,
        dropped: dropped as u32,
        dropped_total,
        addresses: addresses as u32,
        nanos: nanos as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pace_is_the_number_of_ticks_that_really_passed() {
        let mut pace = Pace::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);

        assert_eq!(pace.per_second(at(0), 100), 0);
        assert_eq!(pace.per_second(at(1), 130), 30);
        assert_eq!(pace.per_second(at(5), 250), 30);

        assert_eq!(pace.per_second(at(10), 300), 10);
        assert_eq!(pace.marks.len(), 2);
    }

    #[test]
    fn cpu_counts_everything_but_idle_and_waiting_as_work() {
        let stat = "cpu  10 1 20 100 5 2 3 4 0 0\ncpu0 5 0 10 50 2 1 1 2 0 0\ncpu1 5 1 10 50 3 1 2 2 0 0\nintr 1\n";

        let expected = Cpu {
            busy: 40,
            total: 145,
            cores: 2,
        };
        assert_eq!(cpu(stat), Some(expected));
        assert_eq!(cpu("nonsense"), None);
    }

    #[test]
    fn memory_that_can_be_freed_is_not_used() {
        let meminfo = "MemTotal:  1024000 kB\nMemFree:  10000 kB\nMemAvailable:  512000 kB\n";

        assert_eq!(memory(meminfo), Some((500, 1000)));
    }

    #[test]
    fn network_adds_up_everything_but_the_loopback() {
        let dev = "Inter-|   Receive\n face |bytes\n    lo: 999 1 0 0 0 0 0 0 999 1 0 0 0 0 0 0\n  eth0: 100 1 0 0 0 0 0 0 200 1 0 0 0 0 0 0\n  eth1:5 1 0 0 0 0 0 0 7 1 0 0 0 0 0 0\n";

        let expected = Network {
            received: 105,
            sent: 207,
        };
        assert_eq!(network(dev), expected);
    }

    #[test]
    fn shield_is_read_only_when_it_is_whole() {
        let expected = Shield {
            passed: 812,
            dropped: 5,
            dropped_total: 12304,
            addresses: 41,
            nanos: 62,
        };
        assert_eq!(shield("812 5 12304 41 62\n"), Some(expected));
        assert_eq!(shield("812 5 12304"), None);
        assert_eq!(shield("812 5 12304 41 many"), None);
    }
}
