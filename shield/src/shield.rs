use std::{
    collections::HashMap, env, error::Error, ffi::CString, fs, net::Ipv4Addr, path::PathBuf,
    process, time::Duration,
};

use aya::{
    Ebpf, EbpfLoader, Pod, include_bytes_aligned,
    maps::{self, MapData, PerCpuArray},
    programs::{Xdp, XdpMode},
};
use tokio::{signal::ctrl_c, time::interval};

use sender::Sender;

#[path = "../../shield-ebpf/src/sender.rs"]
#[allow(dead_code)]
mod sender;

const DEFAULT_PORT: u16 = 3000;
const DEFAULT_LIMIT: u64 = 1000;
const SECOND: Duration = Duration::from_secs(1);
const REPORT: u64 = 5;
const NAMED: usize = 5;

#[repr(transparent)]
#[derive(Clone, Copy)]
struct Known(Sender);

unsafe impl Pod for Known {}

#[tokio::main(flavor = "current_thread")]
pub async fn main() {
    let Some(interface) = env::args().nth(1) else {
        eprintln!("usage: PORT=3000 LIMIT=1000 crustank-shield <network interface>");
        process::exit(2);
    };
    let port = setting("PORT", DEFAULT_PORT);
    let limit = setting("LIMIT", DEFAULT_LIMIT);
    if let Err(error) = guard(&interface, port, limit).await {
        eprintln!("cannot guard {interface}: {error}");
        process::exit(1);
    }
}

fn setting<T: std::str::FromStr>(name: &str, default: T) -> T {
    match env::var(name) {
        Err(_) => default,
        Ok(value) => value.parse().unwrap_or_else(|_| {
            eprintln!("{name} must be a number, got {value}");
            process::exit(2);
        }),
    }
}

async fn guard(interface: &str, port: u16, limit: u64) -> Result<(), Box<dyn Error>> {
    let mut ebpf = EbpfLoader::new()
        .override_global("PORT", &port, true)
        .override_global("LIMIT", &limit, true)
        .load(include_bytes_aligned!(concat!(env!("OUT_DIR"), "/shield")))?;
    let mode = attach(&mut ebpf, interface)?;
    match limit {
        0 => println!("watching port {port} on {interface}, {mode}, nothing is dropped"),
        _ => println!(
            "guarding port {port} on {interface}, {mode}, {limit} packets/s from one address"
        ),
    }

    let verdicts = ebpf.take_map("VERDICTS").ok_or("no VERDICTS")?;
    let senders = ebpf.take_map("SENDERS").ok_or("no SENDERS")?;
    let mut watch = Watch {
        ebpf,
        verdicts: PerCpuArray::try_from(verdicts)?,
        senders: maps::HashMap::try_from(senders)?,
        state: env::var_os("STATE").map(PathBuf::from),
        totals: Totals::default(),
        since_report: Totals::default(),
        dropped: HashMap::new(),
        addresses: 0,
    };
    let mut ticker = interval(SECOND);
    for second in 0_u64.. {
        tokio::select! {
            _ = ticker.tick() => watch.look(second % REPORT == 0)?,
            _ = ctrl_c() => break,
        }
    }
    Ok(())
}

fn attach(ebpf: &mut Ebpf, interface: &str) -> Result<&'static str, Box<dyn Error>> {
    let program: &mut Xdp = ebpf.program_mut("shield").ok_or("no program")?.try_into()?;
    program.load()?;
    let interface = CString::new(interface)?;
    if program.attach(&interface, XdpMode::Driver).is_ok() {
        return Ok("in the network driver");
    }
    program.attach(&interface, XdpMode::Skb)?;
    Ok("in the network stack, because the driver cannot do it")
}

#[derive(Debug, Clone, Copy, Default)]
struct Totals {
    passed: u64,
    dropped: u64,
    runs: u64,
    nanos: u64,
}

struct Watch {
    ebpf: Ebpf,
    verdicts: PerCpuArray<MapData, u64>,
    senders: maps::HashMap<MapData, u32, Known>,
    state: Option<PathBuf>,
    totals: Totals,
    since_report: Totals,
    dropped: HashMap<u32, u64>,
    addresses: usize,
}

impl Watch {
    fn look(&mut self, is_time_to_report: bool) -> Result<(), Box<dyn Error>> {
        let now = self.count()?;
        if is_time_to_report {
            let noisiest = self.noisiest();
            let passed = (now.passed - self.since_report.passed) / REPORT;
            let dropped = (now.dropped - self.since_report.dropped) / REPORT;
            println!("shield: {passed} packets/s let in, {dropped} dropped{noisiest}");
            self.since_report = now;
        }
        if let Some(path) = &self.state {
            let before = self.totals;
            let nanos = (now.nanos - before.nanos) / (now.runs - before.runs).max(1);
            let state = format!(
                "{} {} {} {} {nanos}\n",
                now.passed - before.passed,
                now.dropped - before.dropped,
                now.dropped,
                self.addresses,
            );
            let fresh = path.with_extension("new");
            fs::write(&fresh, state)?;
            fs::rename(&fresh, path)?;
        }
        self.totals = now;
        Ok(())
    }

    fn count(&self) -> Result<Totals, Box<dyn Error>> {
        let info = self.ebpf.program("shield").ok_or("no program")?.info()?;
        Ok(Totals {
            passed: self.verdicts.get(&0, 0)?.iter().sum(),
            dropped: self.verdicts.get(&1, 0)?.iter().sum(),
            runs: info.run_count(),
            nanos: info.run_time().as_nanos() as u64,
        })
    }

    fn noisiest(&mut self) -> String {
        let known: Vec<(u32, u64)> = self
            .senders
            .iter()
            .flatten()
            .map(|(address, sender)| (address, sender.0.dropped))
            .collect();
        self.addresses = known.len();
        let mut fresh: Vec<(u64, u32)> = known
            .iter()
            .map(|(address, dropped)| {
                let before = self.dropped.get(address).copied().unwrap_or(0);
                (dropped.saturating_sub(before), *address)
            })
            .filter(|&(dropped, _)| dropped > 0)
            .collect();
        self.dropped = known
            .into_iter()
            .filter(|&(_, dropped)| dropped > 0)
            .collect();
        fresh.sort_unstable_by(|one, other| other.cmp(one));
        let names: Vec<String> = fresh
            .iter()
            .take(NAMED)
            .map(|&(dropped, address)| {
                format!("{} {}/s", Ipv4Addr::from(address), dropped / REPORT)
            })
            .collect();
        if names.is_empty() {
            String::new()
        } else {
            format!(", noisiest: {}", names.join(", "))
        }
    }
}
