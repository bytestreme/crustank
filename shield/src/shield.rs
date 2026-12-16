use std::{
    collections::HashMap, env, error::Error, ffi::CString, net::Ipv4Addr, process, time::Duration,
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
const REPORT: Duration = Duration::from_secs(5);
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

    let verdicts: PerCpuArray<_, u64> =
        PerCpuArray::try_from(ebpf.take_map("VERDICTS").ok_or("no VERDICTS")?)?;
    let senders: maps::HashMap<_, u32, Known> =
        maps::HashMap::try_from(ebpf.take_map("SENDERS").ok_or("no SENDERS")?)?;
    let mut report = Report::default();
    let mut ticker = interval(REPORT);
    ticker.tick().await;
    loop {
        tokio::select! {
            _ = ticker.tick() => report.print(&verdicts, &senders)?,
            _ = ctrl_c() => return Ok(()),
        }
    }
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

#[derive(Default)]
struct Report {
    totals: [u64; 2],
    dropped: HashMap<u32, u64>,
}

impl Report {
    fn print(
        &mut self,
        verdicts: &PerCpuArray<MapData, u64>,
        senders: &maps::HashMap<MapData, u32, Known>,
    ) -> Result<(), Box<dyn Error>> {
        let mut speeds = [0; 2];
        for (index, total) in self.totals.iter_mut().enumerate() {
            let now: u64 = verdicts.get(&(index as u32), 0)?.iter().sum();
            speeds[index] = (now - *total) / REPORT.as_secs();
            *total = now;
        }
        let [passed, dropped] = speeds;
        println!(
            "shield: {passed} packets/s let in, {dropped} dropped{}",
            self.noisiest(senders)
        );
        Ok(())
    }

    fn noisiest(&mut self, senders: &maps::HashMap<MapData, u32, Known>) -> String {
        let dropped: HashMap<u32, u64> = senders
            .iter()
            .flatten()
            .filter(|(_, sender)| sender.0.dropped > 0)
            .map(|(address, sender)| (address, sender.0.dropped))
            .collect();
        let mut fresh: Vec<(u64, u32)> = dropped
            .iter()
            .map(|(address, &count)| {
                (
                    count - self.dropped.get(address).copied().unwrap_or(0).min(count),
                    *address,
                )
            })
            .filter(|&(count, _)| count > 0)
            .collect();
        self.dropped = dropped;
        fresh.sort_unstable_by(|one, other| other.cmp(one));
        let names: Vec<String> = fresh
            .iter()
            .take(NAMED)
            .map(|&(count, address)| {
                format!("{} {}/s", Ipv4Addr::from(address), count / REPORT.as_secs())
            })
            .collect();
        if names.is_empty() {
            String::new()
        } else {
            format!(", noisiest: {}", names.join(", "))
        }
    }
}
